//! The Settings window is one size in one place whatever tab is open, and lies inside the app
//! window: a row with more choices than fit wraps, a label longer than its column wraps, a long
//! folder path is cut short (its tooltip has all of it), and the tabs stay put while a page scrolls.
//!
//! Before, a wide row widened the whole window: General was 970 points wide and the other tabs
//! about 600, the window moved up and down between tabs, and in a 900 point wide app window the
//! row labels and the Close button of General were cut off at the left.

use std::time::Duration;

use serde_json::json;

use crate::headless::Headless;
use crate::panels::settings::TABS;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);

/// The app window sizes tried: roomy, the desktop minimum, and smaller than that.
const SIZES: [[f32; 2]; 3] = [[1600.0, 1000.0], [900.0, 560.0], [640.0, 480.0]];

fn headless(session: lightcraft_engine::Session, size: [f32; 2]) -> Headless {
    let mut h = Headless::new(LightcraftApp::new(session, Services::default()), size, 1.0);
    // let the first renders finish (a render still running at exit can crash in GPU teardown)
    h.settle(T);
    h
}

fn demo(size: [f32; 2]) -> Headless {
    headless(lightcraft_engine::Session::with_demo(), size)
}

/// Given Settings open on `tab`, drawn until its layout has settled.
fn show(h: &mut Headless, tab: &str) {
    let r = h.request("engine.execute", json!({"command": "app.settings", "params": {"tab": tab}}), T);
    assert_eq!(r["ok"], true, "app.settings {tab}: {r}");
    h.settle(T);
    for _ in 0..4 {
        h.step();
    }
}

/// A folder under the system's temporary one, removed again when the test ends, passed or not.
struct TempFolder(std::path::PathBuf);

impl TempFolder {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("lc-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rect(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

/// The controls the Settings window registers on the tab that is open (and its tab buttons).
fn controls(h: &Headless) -> Vec<(String, egui::Rect)> {
    let named = |id: &str| id.split_once(':').is_some_and(|(_, name)| name.starts_with("settings") || name.starts_with("theme"));
    h.app.widgets.iter().filter(|(id, _)| named(id)).cloned().collect()
}

/// Whether egui has a visible tooltip area, independent of unrelated window text.
fn tooltip_shown(h: &Headless) -> bool {
    h.view.ctx.memory(|m| m.areas().visible_layer_ids().into_iter().any(|layer| layer.order == egui::Order::Tooltip))
}

fn same(a: egui::Rect, b: egui::Rect) -> bool {
    (a.min - b.min).abs().max_elem() < 0.5 && (a.max - b.max).abs().max_elem() < 0.5
}

#[test]
fn the_window_keeps_its_size_and_place_from_tab_to_tab() {
    for size in SIZES {
        let mut h = demo(size);
        // Given the first tab, when every other tab is opened in turn
        show(&mut h, "general");
        let first = rect(&h, "dialog:window");
        for (tab, _) in TABS.iter().chain(crate::panels::settings::MODEL_DETAILS) {
            show(&mut h, tab);
            // Then the window has not moved or changed size
            let now = rect(&h, "dialog:window");
            assert!(same(first, now), "{size:?}: Settings is {now:?} on {tab}, and was {first:?} on general");
        }
        // And going back to the first tab finds it as it was
        show(&mut h, "general");
        assert!(same(first, rect(&h, "dialog:window")), "{size:?}: general again");
    }
}

#[test]
fn every_tab_keeps_its_controls_inside_the_window() {
    for size in SIZES {
        let mut h = demo(size);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
        for (tab, _) in TABS.iter().chain(crate::panels::settings::MODEL_DETAILS) {
            // When a tab is opened
            show(&mut h, tab);
            // Then the Settings window lies inside the app window
            let window = rect(&h, "dialog:window");
            assert!(screen.contains_rect(window), "{size:?} {tab}: Settings {window:?} runs off the {screen:?} window");
            // And no control reaches past its left or right edge
            // (the page is everything the tab drew, whether or not it has a name of its own; a
            // control past the room for it would be clipped there, inside the window's margin)
            let (page, room) = (rect(&h, "settings:page"), rect(&h, "settings:pageRoom"));
            assert!(
                page.left() >= room.left() - 0.5 && page.right() <= room.right() + 0.5,
                "{size:?} {tab}: the page {page:?} is wider than the room for it {room:?}"
            );
            assert!(window.contains_rect(room), "{size:?} {tab}: the page's room {room:?} is inside Settings {window:?}");
            for (id, r) in controls(&h) {
                let within = if id.contains("settingsTab-") { window } else { room };
                assert!(r.left() >= within.left() - 0.5 && r.right() <= within.right() + 0.5, "{size:?} {tab}: {id} {r:?} is outside {within:?}");
            }
        }
    }
}

#[test]
fn a_row_of_many_choices_wraps_under_itself() {
    // Given an app window too narrow for the cache sizes in one line
    let mut h = demo([420.0, 560.0]);
    show(&mut h, "performance");
    let limits: Vec<egui::Rect> = (0..5).map(|i| rect(&h, &format!("button:settingsMemory-{i}"))).collect();
    // Then they take more than one line
    let first = limits[0];
    assert!(limits.iter().any(|r| r.top() > first.bottom()), "the cache sizes wrap: {limits:?}");
    // And each further line starts under the first choice, not under the row's label
    for r in limits.iter().filter(|r| r.top() > first.bottom()) {
        assert!(r.left() >= first.left() - 0.5, "{r:?} starts left of the first size {first:?}");
    }
    assert!(
        limits.iter().filter(|r| r.top() > first.bottom()).any(|r| (r.left() - first.left()).abs() < 0.5),
        "a wrapped line starts at the first choice"
    );
}

#[test]
fn a_label_longer_than_its_column_leaves_the_controls_in_line() {
    // Given Performance, whose "Forget unchanged photos" label is wider than the label column
    let mut h = demo([1600.0, 1000.0]);
    show(&mut h, "performance");
    // Then its choices start where the choices of a short label do
    let (short, long) = (rect(&h, "button:settingsPreview-0"), rect(&h, "button:settingsForgetLocal-0"));
    assert!((short.left() - long.left()).abs() < 0.5, "Preview size starts at {} and Forget unchanged photos at {}", short.left(), long.left());
}

#[test]
fn a_long_library_folder_is_cut_short_and_its_tooltip_has_all_of_it() {
    // Given a library in a folder with a very long path
    let base = TempFolder::new("settings-window");
    let dir =
        base.0.join("photographs-from-2019-to-2026-kept-on-the-second-external-drive-that-nobody-wants-to-type-twice").join("the-master-library");
    std::fs::create_dir_all(&dir).unwrap();
    let mut session = lightcraft_engine::Session::new().with_fs();
    session.open_library(&dir, true).unwrap();
    let path = dir.display().to_string();

    let mut h = headless(session, [1600.0, 1000.0]);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
    // When Settings opens on General, which shows where the library is
    show(&mut h, "general");
    let general = rect(&h, "dialog:window");
    show(&mut h, "display");
    // Then the window is as wide as on a tab without a path
    assert!(same(general, rect(&h, "dialog:window")), "General is {general:?} with a long path, Display is {:?}", rect(&h, "dialog:window"));
    show(&mut h, "general");
    assert!(screen.contains_rect(general), "Settings {general:?} runs off the {screen:?} window");
    // And the path is cut short, inside the window
    let location = rect(&h, "text:settingsLocation");
    let room = rect(&h, "settings:pageRoom");
    assert!(location.right() <= room.right() + 0.5, "the path {location:?} stays inside the room for the page {room:?}");
    let texts = h.painted_text();
    assert!(!texts.iter().any(|text| text.contains(&path)), "the whole path is not drawn in the row");
    // And what is left of it is its end, which says which library this is
    let name = "the-master-library";
    assert!(path.ends_with(name));
    assert!(
        texts.iter().any(|text| text.starts_with('…') && text.ends_with(name)),
        "the row keeps the end of the path: {:?}",
        texts.iter().filter(|t| t.contains("library")).collect::<Vec<_>>()
    );
    // And resting the pointer on it shows the whole path
    assert_eq!(h.request("ui.hoverWidget", json!({"id": "text:settingsLocation"}), T)["ok"], true);
    assert!(
        h.step_until(T, |h| tooltip_shown(h) && h.painted_text().iter().any(|text| text.contains(&path))),
        "the tooltip layer shows the whole path"
    );

    // And the same holds for the folder Auto Import watches, which stays on one line
    let watched = h.app.run("library.autoImport", json!({"folder": path}));
    assert!(watched.is_ok(), "{watched:?}");
    show(&mut h, "import");
    // (the row is at the foot of the page: scrolled to, so that it is drawn however long the page is)
    let window = rect(&h, "dialog:window");
    h.request("ui.move", json!({"x": window.center().x, "y": window.center().y}), T);
    for _ in 0..6 {
        h.request("ui.scroll", json!({"dy": -400.0}), T);
        h.step();
    }
    h.settle(T);
    let (folder, room) = (rect(&h, "text:settingsAutoFolder"), rect(&h, "settings:pageRoom"));
    assert!(room.intersects(folder), "the watched folder {folder:?} is in view in {room:?}");
    assert!(folder.height() < 24.0 && folder.right() <= room.right(), "the watched folder {folder:?} is one line inside {room:?}");
    assert!(h.painted_text().iter().any(|text| text.starts_with('…') && text.ends_with(name)), "and keeps its end");
    // And Choose… stays on that line, inside the room, whatever length the path is cut to: the
    // path takes what the button leaves (the folders' names vary, so the cut falls everywhere)
    for n in 0..14 {
        let path = format!("{path}/{}/{name}", "d".repeat(2 + 3 * n));
        std::fs::create_dir_all(&path).unwrap();
        assert!(h.app.run("library.autoImport", json!({"folder": path})).is_ok());
        h.settle(T);
        for _ in 0..4 {
            h.step();
        }
        let (folder, button) = (rect(&h, "text:settingsAutoFolder"), rect(&h, "button:settingsAutoFolder"));
        assert!(button.right() <= room.right() + 0.5, "Choose… {button:?} is inside {room:?} (path of {n})");
        assert!((button.center().y - folder.center().y).abs() < 6.0, "Choose… {button:?} is on the line of the path {folder:?} (path of {n})");
        assert!(folder.right() <= button.left(), "the path {folder:?} ends before Choose… {button:?} (path of {n})");
    }
    drop(h);
}

#[test]
fn library_default_stays_on_the_line_of_the_smart_previews_folder_whatever_its_length() {
    // Given libraries whose folder names grow in steps (the smart previews folder is `Smart Previews` in
    // each, so its path is cut at a different place every time, and some cut leaves less room than the note needs)
    let base = TempFolder::new("settings-smart");
    for n in 0..24 {
        let dir = base.0.join(format!("photographs-kept-on-the-second-external-drive-{n}")).join("m".repeat(2 + 3 * n));
        std::fs::create_dir_all(&dir).unwrap();
        let mut session = lightcraft_engine::Session::new().with_fs();
        session.open_library(&dir, true).unwrap();
        let mut h = headless(session, [1600.0, 1000.0]);
        // When Performance is scrolled to the foot of its page
        show(&mut h, "performance");
        let window = rect(&h, "dialog:window");
        h.request("ui.move", json!({"x": window.center().x, "y": window.center().y}), T);
        for _ in 0..6 {
            h.request("ui.scroll", json!({"dy": -400.0}), T);
            h.step();
        }
        h.settle(T);
        // Then "(library default)" stays inside the room, on the line of the path, after it
        let room = rect(&h, "settings:pageRoom");
        let (smart, note) = (rect(&h, "text:settingsSmartFolder"), rect(&h, "text:settingsSmartDefault"));
        assert!(room.intersects(smart) && room.intersects(note), "the smart previews folder {smart:?} {note:?} is in view in {room:?} (name of {n})");
        assert!(note.right() <= room.right() + 0.5, "(library default) {note:?} is inside {room:?} (name of {n})");
        assert!((note.center().y - smart.center().y).abs() < 6.0, "(library default) {note:?} is on the line of the path {smart:?} (name of {n})");
        assert!(smart.right() <= note.left(), "the path {smart:?} ends before (library default) {note:?} (name of {n})");
        drop(h);
    }
}

#[test]
fn a_short_path_is_shown_whole_and_has_no_tooltip() {
    // Given the in-memory library, whose Location is a short sentence
    let mut h = demo([1600.0, 1000.0]);
    show(&mut h, "general");
    let location = "In memory — nothing is saved";
    assert!(h.painted_text().iter().any(|text| text == location), "it is all there");
    assert!(!tooltip_shown(&h), "no tooltip before hovering the location");
    assert_eq!(h.request("ui.hoverWidget", json!({"id": "text:settingsLocation"}), T)["ok"], true);
    // Observe every frame for two simulated seconds beyond the configured tooltip delay.
    // A render completing or a toast disappearing may change other text in the window.
    let rest_until = h.time() + f64::from(h.view.ctx.global_style().interaction.tooltip_delay) + 2.0;
    assert!(!tooltip_shown(&h), "no tooltip when hovering the complete location");
    while h.time() < rest_until {
        h.step();
        assert!(!tooltip_shown(&h), "no tooltip for a path that is all there at {}", h.time());
        assert_eq!(
            h.painted_text().iter().filter(|text| text.as_str() == location).count(),
            1,
            "the full location is drawn once throughout the hover"
        );
    }
}

/// How many pixels of `rect` are not `colour` (one pixel per point here).
fn other_than(image: &egui::ColorImage, rect: egui::Rect, colour: egui::Color32) -> usize {
    let [w, h] = image.size;
    let (x0, x1) = (rect.left().round().max(0.0) as usize, (rect.right().round().max(0.0) as usize).min(w));
    let (y0, y1) = (rect.top().round().max(0.0) as usize, (rect.bottom().round().max(0.0) as usize).min(h));
    (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|(x, y)| image.pixels[y * w + x] != colour).count()
}

#[test]
fn a_page_that_goes_on_below_shows_a_scroll_handle_without_the_pointer_on_it() {
    let mut h = demo([900.0, 560.0]);
    // (the pointer is nowhere near the window)
    h.request("ui.move", json!({"x": 5.0, "y": 5.0}), T);
    // The strip at the page's right edge against the dialog's own surface, read at the strip's foot: a handle starts
    // at the top of an unscrolled page and is shorter than it. (The framework dialog's surface is its own colour, not
    // the app's chrome token.)
    let handle = |h: &Headless| {
        let room = rect(h, "settings:pageRoom");
        let image = h.paint();
        let surface = image.pixels[(room.bottom() - 2.0).round() as usize * image.size[0] + (room.right() - 3.0).round() as usize];
        other_than(&image, egui::Rect::from_min_max(egui::pos2(room.right() - 6.0, room.top()), room.max), surface)
    };
    // Given Import, which is taller than the room a 560 pt tall app window has for it
    show(&mut h, "import");
    assert!(rect(&h, "settings:page").height() > rect(&h, "settings:pageRoom").height());
    // Then a handle is drawn at the page's right edge
    assert!(handle(&h) > 40, "Import shows a scroll handle ({} px)", handle(&h));
    // And Display, which fits, has none
    show(&mut h, "display");
    assert!(rect(&h, "settings:page").height() <= rect(&h, "settings:pageRoom").height());
    assert_eq!(handle(&h), 0, "Display has nothing to scroll");
}

#[test]
fn a_window_too_short_for_a_page_of_its_own_scrolls_tabs_and_page_together() {
    // Given an app window far below the desktop minimum
    let mut h = demo([900.0, 220.0]);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
    show(&mut h, "import");
    let window = rect(&h, "dialog:window");
    assert!(screen.contains_rect(window), "Settings {window:?} is inside the {screen:?} window");
    let (tab, page) = (rect(&h, "button:settingsTab-import"), rect(&h, "check:settings.perCamera"));
    // When it is scrolled
    h.request("ui.move", json!({"x": window.center().x, "y": window.center().y}), T);
    for _ in 0..3 {
        h.request("ui.scroll", json!({"dy": -120.0}), T);
        h.step();
    }
    h.settle(T);
    // Then the tabs and the page move as one, so every setting can still be reached
    let (tab_now, page_now) = (rect(&h, "button:settingsTab-import"), rect(&h, "check:settings.perCamera"));
    assert!(page_now.top() < page.top() - 50.0, "the page scrolled: {page:?} -> {page_now:?}");
    assert!(((tab.top() - tab_now.top()) - (page.top() - page_now.top())).abs() < 0.5, "tabs and page moved together");
    assert!(same(window, rect(&h, "dialog:window")), "the window did not move");
}

#[test]
fn the_tabs_stay_put_while_a_page_scrolls() {
    // Given a page taller than the window has room for
    let mut h = demo([900.0, 560.0]);
    show(&mut h, "import");
    let window = rect(&h, "dialog:window");
    let tabs: Vec<egui::Rect> = TABS.iter().map(|(id, _)| rect(&h, &format!("button:settingsTab-{id}"))).collect();
    let page_before = rect(&h, "check:settings.perCamera");
    // When the page is scrolled
    h.request("ui.move", json!({"x": window.center().x, "y": window.center().y}), T);
    for _ in 0..3 {
        h.request("ui.scroll", json!({"dy": -120.0}), T);
        h.step();
    }
    h.settle(T);
    // Then the page moved
    let page_after = rect(&h, "check:settings.perCamera");
    assert!(page_after.top() < page_before.top() - 50.0, "the page scrolled: {page_before:?} -> {page_after:?}");
    // And the tabs and the window did not
    for ((id, _), before) in TABS.iter().zip(tabs) {
        assert!(same(before, rect(&h, &format!("button:settingsTab-{id}"))), "tab {id} moved");
    }
    assert!(same(window, rect(&h, "dialog:window")), "the window moved");
}

#[test]
fn each_tab_remembers_how_far_it_was_scrolled() {
    let mut h = demo([900.0, 560.0]);
    show(&mut h, "interface");
    let fresh = rect(&h, "button:settingsAppearance-0");
    // Given Import scrolled down
    show(&mut h, "import");
    let window = rect(&h, "dialog:window");
    let top = rect(&h, "check:settings.perCamera").top();
    h.request("ui.move", json!({"x": window.center().x, "y": window.center().y}), T);
    for _ in 0..3 {
        h.request("ui.scroll", json!({"dy": -120.0}), T);
        h.step();
    }
    h.settle(T);
    // (the wheel's smooth scroll may still be a point short of where it stops: measured once it is at rest)
    let mut scrolled = rect(&h, "check:settings.perCamera").top();
    for _ in 0..30 {
        h.step();
        let now = rect(&h, "check:settings.perCamera").top();
        if now == scrolled {
            break;
        }
        scrolled = now;
    }
    assert!(scrolled < top - 50.0);
    // When another tab is opened, it starts at its top
    show(&mut h, "interface");
    let mode = rect(&h, "button:settingsAppearance-0");
    assert!(same(fresh, mode), "Interface is at its top, as when first opened: {fresh:?} -> {mode:?}");
    // And Import is where it was left
    show(&mut h, "import");
    let back = rect(&h, "check:settings.perCamera").top();
    assert!((back - scrolled).abs() < 0.5, "Import is where it was left: {top} scrolled to {scrolled}, back at {back}");
    // And it is still there when Settings is closed and opened again (documented in What's New)
    assert_eq!(h.request("ui.dialog.cancel", json!({}), T)["ok"], true);
    h.settle(T);
    show(&mut h, "import");
    assert!((rect(&h, "check:settings.perCamera").top() - scrolled).abs() < 0.5, "Import is where it was left after a reopen");
}

#[test]
fn the_language_row_can_go_back_to_the_system_s_language() {
    // Given the system's language is Russian and a language chosen in Settings ▸ General
    crate::i18n::set_default_language(crate::i18n::Locale::Ru);
    // (`LIGHTCRAFT_LANGUAGE`, when the environment sets it, wins over the installed default)
    let host = crate::i18n::default_language();
    // and a chosen language that is not the system's
    let chosen = if host == crate::i18n::Locale::De { crate::i18n::Locale::Fr } else { crate::i18n::Locale::De };
    let mut h = demo([1600.0, 1000.0]);
    show(&mut h, "general");
    let pick = |h: &mut Headless, key: &str| {
        for id in ["combo:settingsLanguage".to_string(), format!("settingsLanguage:{key}")] {
            let r = h.request("ui.clickWidget", json!({"id": id}), T);
            assert_eq!(r["ok"], true, "{id}: {r}");
            h.step();
            h.step();
        }
    };
    pick(&mut h, chosen.code());
    assert_eq!((h.app.ui.language, h.app.ui.follow_system_language), (chosen, false));
    // When Sync with System is chosen (the first choice)
    pick(&mut h, "system");
    // Then the language is the system's at once, and the choice is remembered
    assert_eq!((h.app.ui.language, h.app.ui.follow_system_language), (host, true));
    assert_eq!(crate::i18n::language(), host);
    let saved = serde_json::to_string(&h.app.ui).unwrap();
    assert!(saved.contains(r#""followSystemLanguage":true"#), "{saved}");
    crate::i18n::set_language(crate::i18n::Locale::En);
}

/// Settings ▸ General ▸ Language is where the interface language is chosen (Edit has no Language
/// menu): a dropdown, each choice of which switches the app at once.
#[test]
fn each_language_choice_in_general_switches_the_interface() {
    let mut h = demo([1600.0, 1000.0]);
    show(&mut h, "general");
    let picker = crate::i18n::Locale::for_picker();
    assert!(!h.app.widgets.iter().any(|(id, _)| id.starts_with("button:settingsLanguage-")), "no row of language buttons");
    for (i, language) in picker.iter().enumerate() {
        for id in ["combo:settingsLanguage".to_string(), format!("settingsLanguage:{}", language.code())] {
            let r = h.request("ui.clickWidget", json!({"id": id}), T);
            assert_eq!(r["ok"], true, "{language:?} {id}: {r}");
            h.step();
            h.step();
        }
        assert_eq!(h.app.ui.language, *language, "choice {i}");
        assert_eq!(crate::i18n::language(), *language, "choice {i} is applied at once");
    }
    crate::i18n::set_language(crate::i18n::Locale::En);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn unqualified_aesthetics_settings_never_offers_a_fake_model_or_enables_it() {
    if lightcraft_engine::embedded_aesthetic_available() {
        return;
    }
    let mut h = demo([1025.0, 700.0]);
    show(&mut h, "aesthetics");
    assert_eq!(h.app.session.aesthetic_status(), lightcraft_engine::AestheticStatus::Off);
    assert!(h.painted_text().iter().any(|s| s.contains("No qualified local model")));
    assert!(!h.app.widgets.iter().any(|(id, _)| id == "settings:aestheticEnable" || id == "settings:aestheticInstall"));
}

#[test]
fn ai_models_is_one_tab_with_reachable_legacy_details() {
    let mut h = demo([1280.0, 800.0]);
    show(&mut h, "models");
    let has = |h: &Headless, name: &str| h.app.widgets.iter().any(|(id, _)| id == name);
    for name in ["heading:Face readings", "heading:Aesthetics", "heading:RAW denoise", "heading:AI masks", "heading:AI defringe"] {
        assert!(has(&h, name), "missing {name}");
    }
    for (tab, heading) in [
        ("faces", "heading:Face recognition"),
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        ("aesthetics", "heading:Aesthetics"),
        ("denoise", "heading:AI Denoise"),
        ("aidefringe", "heading:AI Defringe"),
    ] {
        show(&mut h, tab);
        assert!(has(&h, "button:settingsTab-models"));
        for old in ["faces", "aesthetics", "denoise", "aidefringe"] {
            assert!(!has(&h, &format!("button:settingsTab-{old}")));
        }
        assert!(has(&h, heading));
        // Use the already visible AI Models tab to return instead of adding a redundant button that consumes page height.
        assert_eq!(h.request("ui.clickWidget", json!({"id":"button:settingsTab-models"}), T)["ok"], true);
        h.settle(T);
        assert_eq!(h.app.ui.dialog, Some(crate::state::Dialog::Settings { tab: "models".into() }));
    }
}
#[test]
fn ai_models_licence_review_is_local_and_retires_on_route_aba() {
    let tmp = TempFolder::new("ai-models-review");
    let mut s = lightcraft_engine::Session::new().with_fs();
    let face = tmp.0.join("faces");
    let denoise = tmp.0.join("denoise");
    std::fs::create_dir_all(&face).unwrap();
    std::fs::create_dir_all(&denoise).unwrap();
    s.face_models_dir = Some(face);
    s.set_denoise_models_dir(Some(denoise));
    let mut h = headless(s, [1280.0, 800.0]);
    h.view.ctx.enable_accesskit();
    show(&mut h, "models");
    let select = "check:modelsSelect-yunet-2023mar";
    let accept = "button:modelsAcceptSelected";
    // after same fresh face/denoise dirs + show models:
    assert_eq!(h.app.session.ai_models_snapshot()["batch"]["state"], "idle");
    assert!(!crate::control::widget_hit(&h.app, accept).is_some_and(|hit| hit.enabled));
    let review = |h: &mut Headless| {
        assert_eq!(h.request("ui.clickWidget", json!({"id":select}), T)["ok"], true);
        assert!(h.step_until(T, |h| crate::control::widget_hit(&h.app, accept).is_some_and(|hit| hit.enabled)));
    };
    review(&mut h);
    assert!(h.painted_text().iter().any(|s| s.contains("MIT")));
    assert!(h.painted_text().iter().any(|s| s.contains("github.com")));
    assert_eq!(h.app.session.ai_models_snapshot()["batch"]["state"], "idle");
    let old = crate::control::widget_hit(&h.app, accept).unwrap().id;
    h.app.run("app.settings", json!({"tab":"general"})).unwrap();
    h.app.run("app.settings", json!({"tab":"models"})).unwrap();
    h.step();
    h.settle(T);
    assert!(!crate::control::widget_hit(&h.app, accept).is_some_and(|hit| hit.enabled));
    review(&mut h);
    let current = crate::control::widget_hit(&h.app, accept).unwrap().id;
    assert_ne!(old, current);
    h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Click,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: old.accesskit_id(),
        data: None,
    }));
    h.step();
    assert_eq!(h.app.session.ai_models_snapshot()["batch"]["state"], "idle");
    assert_eq!(h.request("ui.clickWidget", json!({"id":select}), T)["ok"], true);
    h.settle(T);
    assert!(!crate::control::widget_hit(&h.app, accept).is_some_and(|hit| hit.enabled));
    assert_eq!(h.app.session.ai_models_snapshot()["batch"]["state"], "idle");
    // Optional manual/unqualified checkboxes absent in this phase. embedded NIMA only when embedded_aesthetic_available; selected row displays real licence and zero transfer.
}

#[test]
fn ai_models_local_receipt_repick_retires_stale_native_accept() {
    let tmp = TempFolder::new("ai-models-local-aba");
    std::fs::create_dir_all(&tmp.0).unwrap();
    let mut sess = lightcraft_engine::Session::new().with_fs();
    sess.face_models_dir = Some(tmp.0.join("faces"));
    let a = tmp.0.join("A.onnx");
    let b = tmp.0.join("B.onnx");
    std::fs::write(&a, lightcraft_faces::synthetic::tiny_embedder_model(64)).unwrap();
    std::fs::write(&b, lightcraft_faces::synthetic::tiny_embedder_model(96)).unwrap();
    let mut h = headless(sess, [1280.0, 800.0]);
    h.view.ctx.enable_accesskit();
    h.app.run("dialog.faceModel", json!({"path":a.to_string_lossy()})).unwrap();
    h.settle(T);
    assert_eq!(h.request("ui.clickWidget", json!({"id":"check:modelsSelectLocal"}), T)["ok"], true);
    assert!(h.step_until(T, |h| crate::control::widget_hit(&h.app, "button:modelsAcceptSelected").is_some_and(|hit| hit.enabled)));
    let old = crate::control::widget_hit(&h.app, "button:modelsAcceptSelected").unwrap().id;
    h.app.run("dialog.faceModel", json!({"path":b.to_string_lossy()})).unwrap();
    h.settle(T);
    assert!(!crate::control::widget_hit(&h.app, "button:modelsAcceptSelected").is_some_and(|hit| hit.enabled));
    assert_eq!(crate::panels::settings::models::local_info(&h.app).unwrap()["fileName"], "B.onnx");
    assert_eq!(h.request("ui.clickWidget", json!({"id":"check:modelsSelectLocal"}), T)["ok"], true);
    assert!(h.step_until(T, |h| crate::control::widget_hit(&h.app, "button:modelsAcceptSelected").is_some_and(|hit| hit.enabled && hit.id != old)));
    h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Click,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: old.accesskit_id(),
        data: None,
    }));
    h.step();
    assert!(!tmp.0.join("faces").exists());
    assert_eq!(crate::panels::settings::models::local_info(&h.app).unwrap()["fileName"], "B.onnx");
    h.app.run("app.settings", json!({"tab":"general"})).unwrap();
    h.app.run("app.settings", json!({"tab":"models"})).unwrap();
    h.settle(T);
    assert!(crate::panels::settings::models::local_info(&h.app).is_none());
    assert!(!tmp.0.join("faces").exists());
}

/// Settings registers two sizing-local page rooms before its real global
/// page room. Input must use the last registration, exactly as the native
/// control channel does; a first-match room can put the pointer outside the
/// dialog at 1280px and make every wheel event miss.
fn model_room(h: &Headless) -> egui::Rect {
    let room = crate::control::widget_rect(&h.app, "settings:pageRoom").expect("real Models page room");
    let dialog = crate::control::widget_rect(&h.app, "dialog:window").expect("real Settings window");
    assert!(dialog.contains(room.center()), "model wheel origin {room:?} is outside Settings {dialog:?}");
    room
}

fn assert_model_room_owner(h: &Headless, size: [f32; 2]) {
    let room = model_room(h);
    let rooms: Vec<_> = h.app.widgets.iter().filter(|(id, _)| id == "settings:pageRoom").map(|(_, r)| *r).collect();
    assert_eq!(rooms.last().copied(), Some(room));
    if let Some(first) = rooms.first().filter(|first| **first != room && size[0] >= 1280.0) {
        assert!(!room.contains(first.center()), "the sizing-local pointer origin is not the real page's wheel target: {rooms:?}");
    }
}

fn model_wheel(h: &mut Headless, dy: f32) {
    let room = model_room(h);
    h.events.push(egui::Event::PointerMoved(room.center()));
    h.events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, dy),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
}

fn reveal_model_widget(h: &mut Headless, id: &str, dy: f32, steps: usize) -> bool {
    let visible = |h: &Headless| {
        crate::control::widget_hit(&h.app, id).is_some_and(|hit| {
            let ctx = &h.view.ctx;
            let interact = ctx.layer_transform_to_global(hit.layer_id).map_or(hit.interact_rect, |t| t * hit.interact_rect);
            hit.enabled && interact.intersect(model_room(h)).is_positive()
        })
    };
    for _ in 0..steps {
        if visible(h) {
            return true;
        }
        model_wheel(h, dy);
        h.step();
        h.step();
    }
    visible(h)
}

/// Reachability of a partial clipped row is not enough for a deferred control
/// click: its move, press and release are delivered on different frames.
fn model_click_rect(h: &Headless, id: &str) -> Option<egui::Rect> {
    let r = crate::control::widget_rect(&h.app, id)?;
    let room = crate::control::widget_rect(&h.app, "settings:pageRoom")?;
    let hit = crate::control::widget_hit(&h.app, id)?;
    let ctx = &h.view.ctx;
    let interact = ctx.layer_transform_to_global(hit.layer_id).map_or(hit.interact_rect, |t| t * hit.interact_rect);
    (hit.enabled
        && r.is_positive()
        && room.expand(0.5).contains_rect(r)
        && interact.contains(r.center())
        && crate::panels::notices::allows_target(&h.app, Some(hit))
        && crate::control::widget_target_visible(ctx, Some(hit), r.center()))
    .then_some(r)
}

/// Keep the same wheel budget, but wait for the scrolling geometry to settle
/// before issuing a click. Never retry a failed click or bypass its stale hit fence.
fn reveal_model_click(h: &mut Headless, id: &str, dy: f32, steps: usize) -> bool {
    for i in 0..=steps {
        if let Some(mut last) = model_click_rect(h, id) {
            let mut stable = 0;
            for _ in 0..36 {
                h.step();
                let Some(now) = model_click_rect(h, id) else { break };
                if same(last, now) && h.view.ctx.input(|input| input.smooth_scroll_delta.length_sq() < 0.01) {
                    stable += 1;
                    if stable == 4 {
                        return true;
                    }
                } else {
                    stable = 0;
                }
                last = now;
            }
        }
        if i == steps {
            break;
        }
        model_wheel(h, dy);
        h.step();
        h.step();
    }
    false
}

fn click_revealed_model(h: &mut Headless, id: &str, size: [f32; 2]) {
    let before = crate::control::widget_rect(&h.app, id);
    let hit = crate::control::widget_hit(&h.app, id);
    let reply = h.request("ui.clickWidget", json!({"id":id}), T);
    assert_eq!(
        reply["ok"],
        true,
        "{size:?}: actual click {id} failed: {reply}; before {before:?}, hit {hit:?}; after {:?}, hit {:?}, room {:?}",
        crate::control::widget_rect(&h.app, id),
        crate::control::widget_hit(&h.app, id),
        crate::control::widget_rect(&h.app, "settings:pageRoom"),
    );
}

#[test]
fn ai_models_single_approval_stays_reachable_while_scrolling_terms() {
    let tmp = TempFolder::new("pinned-model-bar");
    for size in [[1280.0, 800.0], [900.0, 560.0]] {
        let mut s = lightcraft_engine::Session::new().with_fs();
        s.face_models_dir = Some(tmp.0.join("faces"));
        s.set_denoise_models_dir(Some(tmp.0.join("denoise")));
        let mut h = headless(s, size);
        h.view.ctx.enable_accesskit();
        show(&mut h, "models");
        let bar = "settings:modelsApprovalBar";
        let accept = "button:modelsAcceptSelected";
        let first = "check:modelsSelect-yunet-2023mar";
        let people = "button:modelsDetails-sface-2021dec";
        let pinned = h.app.widgets.iter().any(|(id, _)| id == bar);
        if size[0] == 1280.0 {
            assert!(pinned, "normal Settings should pin model approval");
        }
        let room = model_room(&h);
        assert!(reveal_model_click(&mut h, first, -120.0, 12));
        click_revealed_model(&mut h, first, size);
        h.step();
        assert!(h.step_until(T, |h| crate::control::widget_hit(&h.app, accept).is_some_and(|hit| hit.enabled)));
        let old = crate::control::widget_hit(&h.app, accept).unwrap().id;
        let old_rect = rect(&h, accept);
        if pinned {
            assert!(rect(&h, bar).contains_rect(old_rect));
            assert!(rect(&h, bar).max.y <= room.min.y + 1.0);
        }
        let reached = reveal_model_widget(&mut h, people, -120.0, 20);
        assert!(
            reached,
            "recognition detail must be reachable at {size:?}; original room {room:?}, current room {:?}, target {:?}, hit {:?}, heading {:?}, SFace row {:?}",
            crate::control::widget_rect(&h.app, "settings:pageRoom"),
            crate::control::widget_rect(&h.app, people),
            crate::control::widget_hit(&h.app, people),
            crate::control::widget_rect(&h.app, "heading:People recognition"),
            crate::control::widget_rect(&h.app, "models:row:sface-2021dec"),
        );
        // The heading owns Settings now; independently reveal a recognition
        // model row before asserting the actual unavailable reason.
        assert!(reveal_model_widget(&mut h, "models:row:sface-2021dec", -120.0, 20), "recognition row must be reachable");
        for id in ["check:modelsSelect-sface-2021dec", "check:modelsSelect-auraface-v1"] {
            assert!(!crate::control::widget_hit(&h.app, id).is_some_and(|hit| hit.enabled));
        }
        assert!(h.painted_text().iter().any(|s| s.contains("Built-in download is not qualified")));

        if pinned {
            assert!(same(rect(&h, accept), old_rect), "only the terms should scroll");
        }
        assert_eq!(h.app.widgets.iter().filter(|(id, _)| id == accept).count(), 1);
        assert_model_room_owner(&h, size);
        assert!(
            reveal_model_click(&mut h, first, 120.0, 20),
            "{size:?}: YuNet checkbox must be fully visible and settled; target {:?}, hit {:?}, room {:?}",
            crate::control::widget_rect(&h.app, first),
            crate::control::widget_hit(&h.app, first),
            crate::control::widget_rect(&h.app, "settings:pageRoom"),
        );
        click_revealed_model(&mut h, first, size);
        h.settle(T);
        assert!(!crate::control::widget_hit(&h.app, accept).is_some_and(|hit| hit.enabled), "deselecting YuNet must disable acceptance");
        assert!(reveal_model_click(&mut h, first, 120.0, 0), "{size:?}: YuNet checkbox must remain settled after deselection");
        click_revealed_model(&mut h, first, size);
        h.step();
        if !pinned {
            assert!(reveal_model_widget(&mut h, accept, 120.0, 20));
        }
        assert!(h.step_until(T, |h| crate::control::widget_hit(&h.app, accept).is_some_and(|hit| hit.enabled && hit.id != old)));
        h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: old.accesskit_id(),
            data: None,
        }));
        h.step();
        assert_eq!(h.app.session.ai_models_snapshot()["batch"]["state"], "idle");
        assert_eq!(h.app.session.execute("faces.models.downloads", &json!({})).unwrap()["downloads"], json!([]));
    }
}

#[test]
fn ai_models_compact_catalog_visible_at_desktop_minimum() {
    let tmp = TempFolder::new("model-catalog-density");
    for size in [[1280.0, 800.0], [900.0, 560.0]] {
        let mut s = lightcraft_engine::Session::new().with_fs();
        s.face_models_dir = Some(tmp.0.join("faces"));
        s.set_denoise_models_dir(Some(tmp.0.join("denoise")));
        let mut h = headless(s, size);
        show(&mut h, "models");
        let room = model_room(&h);
        for id in ["check:modelsSelect-yunet-2023mar", "check:modelsSelect-rawnind-bayer-rawmakase"] {
            assert!(room.expand(1.0).contains_rect(rect(&h, id)), "initial {size:?}: {id} outside body");
        }
        for id in
            ["models:row:yunet-2023mar", "models:row:rawnind-bayer-rawmakase", "button:modelsDetails-yunet-2023mar", "button:modelsDetails-builtin"]
        {
            let trailing = room.right() - rect(&h, id).right();
            assert!(trailing >= 6.0, "initial {size:?}: {id} needs scrollbar breathing room, got {trailing}");
        }
        if size[0] == 1280.0 {
            for id in ["heading:Face readings", "heading:RAW denoise", "heading:Aesthetics", "heading:AI masks"] {
                assert!(room.expand(1.0).contains_rect(rect(&h, id)), "initial {size:?}: {id} outside body");
            }
        }
        assert_eq!(h.app.widgets.iter().filter(|(id, _)| id == "button:modelsAcceptSelected").count(), 1);
        assert_eq!(h.app.session.ai_models_snapshot()["batch"]["state"], "idle");
    }
}

#[test]
fn ai_models_inline_terms_preserve_one_approval_without_downloading() {
    let tmp = TempFolder::new("model-inline-terms");
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.face_models_dir = Some(tmp.0.join("faces"));
    s.set_denoise_models_dir(Some(tmp.0.join("denoise")));
    let mut h = headless(s, [1280.0, 800.0]);
    h.view.ctx.enable_accesskit();
    show(&mut h, "models");
    let accept = "button:modelsAcceptSelected";
    let terms = "button:modelsTerms-yunet-2023mar";
    let body = "models:termsBody:yunet-2023mar";
    let has = |h: &Headless, id: &str| h.app.widgets.iter().any(|(w, _)| w == id);
    assert!(h.painted_text().iter().any(|s| s.contains("WIDER FACE")));
    assert!(!has(&h, body));
    assert!(reveal_model_click(&mut h, terms, -120.0, 8));
    click_revealed_model(&mut h, terms, [1280.0, 800.0]);
    h.settle(T);
    assert!(has(&h, body));
    assert!(has(&h, "link:modelsLicence-yunet-2023mar"));
    assert!(has(&h, "link:modelsSource-yunet-2023mar"));
    assert!(h.painted_text().iter().any(|s| s.contains("copyright Shiqi Yu")));
    assert!(!crate::control::widget_hit(&h.app, accept).is_some_and(|hit| hit.enabled));
    assert_eq!(h.request("ui.clickWidget", json!({"id":"check:modelsSelect-yunet-2023mar"}), T)["ok"], true);
    h.settle(T);
    assert!(crate::control::widget_hit(&h.app, accept).is_some_and(|hit| hit.enabled));
    assert!(has(&h, body), "selection must not retire the currently opened offer terms");
    assert_eq!(h.request("ui.clickWidget", json!({"id":terms}), T)["ok"], true);
    h.settle(T);
    assert!(!has(&h, body));
    assert!(crate::control::widget_hit(&h.app, accept).is_some_and(|hit| hit.enabled));
    assert_eq!(h.app.session.ai_models_snapshot()["batch"]["state"], "idle");
    assert_eq!(h.app.session.execute("faces.models.downloads", &json!({})).unwrap()["downloads"], json!([]));
}

/// Use the exact live response id, not a raw rectangle or automation hover probe.
fn focused_ai_model_widget(h: &Headless) -> Option<String> {
    let focus = h.view.ctx.memory(|m| m.focused())?;
    h.app.widget_hits.iter().rev().find(|(_, hit)| hit.id == focus).map(|(name, _)| name.clone())
}

fn assert_model_focus_walk(h: &mut Headless, first: &str, accept: &str, old: egui::Id, pinned: egui::Rect, reverse: bool) {
    let required = [
        first,
        "button:modelsTerms-yunet-2023mar",
        "link:modelsLicence-yunet-2023mar",
        "link:modelsSource-yunet-2023mar",
        "check:modelsSelect-rawnind-bayer-rawmakase",
        "button:modelsTerms-rawnind-bayer-rawmakase",
        "link:modelsLicence-rawnind-bayer-rawmakase",
        "link:modelsSource-rawnind-bayer-rawmakase",
        // Both controls lie below the collapsed sizing pass's old scroll
        // maximum when the inline terms have expanded the measured body.
        "button:modelsDetails-idealo-nima-mobilenetv1-aesthetic-keras216-canonical-v1",
        "button:modelsDetails-ai-defringe",
        "button:modelsDetails-sface-2021dec",
    ];
    let mut seen = std::collections::HashSet::new();
    let mut order = Vec::new();
    let end = if reverse { "field:settingsFilter" } else { "button:dialogOk" };
    for _ in 0..64 {
        let previous = rect(h, first);
        let reply = h.request("ui.key", json!({"key":"Tab","shift":reverse}), T);
        assert_eq!(reply["ok"], true, "{reply}");
        h.settle(T);
        let name = focused_ai_model_widget(h).unwrap_or_else(|| format!("<unregistered:{:?}>", h.view.ctx.memory(|m| m.focused())));
        order.push(name.clone());
        // Every required model control, including the native egui link,
        // must own its fully revealed interaction rectangle.
        if required.contains(&name.as_str())
            || name.starts_with("button:modelsDetails-")
            || name.starts_with("button:modelsTerms-")
            || name.starts_with("link:models")
        {
            assert!(
                model_click_rect(h, &name).is_some(),
                "focus on {name} is clipped; reverse={reverse}, target {:?}, hit {:?}, room {:?}; order {order:?}",
                crate::control::widget_rect(&h.app, &name),
                crate::control::widget_hit(&h.app, &name),
                crate::control::widget_rect(&h.app, "settings:pageRoom"),
            );
            seen.insert(name.clone());
        }
        // Never move the model viewport to the fixed approval/header/footer.
        if name == end || name == accept || name.starts_with("button:settingsTab-") {
            assert!(same(rect(h, first), previous), "focus on fixed control {name} unexpectedly scrolled the model body");
        }
        assert!(same(rect(h, accept), pinned));
        let hit = crate::control::widget_hit(&h.app, accept).unwrap();
        assert!(hit.enabled && hit.id == old, "navigating focus must not change approval intent");
        if name == end {
            break;
        }
    }
    assert_eq!(order.last().map(String::as_str), Some(end), "keyboard traversal must reach {end}; order {order:?}");
    for name in required {
        assert!(seen.contains(name), "missing {name}; reverse={reverse}; order {order:?}");
    }
}

fn assert_model_wheel_away(h: &mut Headless, first: &str, accept: &str, old: egui::Id, pinned: egui::Rect) {
    // Focus YuNet by keyboard, then manually wheel away without moving focus.
    // The reveal follows focus changes, not the old focus after pointer scrolling.
    for _ in 0..24 {
        if focused_ai_model_widget(h).as_deref() == Some(first) {
            break;
        }
        let reply = h.request("ui.key", json!({"key":"Tab"}), T);
        assert_eq!(reply["ok"], true, "{reply}");
        h.settle(T);
    }
    assert_eq!(focused_ai_model_widget(h).as_deref(), Some(first));
    assert!(model_click_rect(h, first).is_some());
    let previous = rect(h, first);
    model_wheel(h, -240.0);
    h.step();
    h.settle(T);
    assert!(rect(h, first).min.y < previous.min.y - 80.0, "pointer wheel must not snap back to previously focused YuNet");
    assert!(same(rect(h, accept), pinned));
    assert_eq!(crate::control::widget_hit(&h.app, accept).unwrap().id, old);
}

fn model_body_heights(h: &Headless) -> Vec<f32> {
    let heights: Vec<_> = h.app.widgets.iter().filter(|(id, _)| id == "settings:page").map(|(_, r)| r.height()).collect();
    assert!(heights.len() > 1, "expected dialog measurement and real model body, got {heights:?}");
    heights
}

/// Each sizing pass has a fixed layout difference from the real panel.
/// Expansion must extend every measured body by the same amount as the
/// real body, or its old maximum clamps the focused row out of view.
fn assert_model_body_measure_grows(h: &Headless, collapsed: &[f32], previous: f32) -> f32 {
    let heights = model_body_heights(h);
    let (&real, measured) = heights.split_last().unwrap();
    let (&collapsed_real, collapsed_measured) = collapsed.split_last().unwrap();
    let growth = real - collapsed_real;
    assert!(growth > previous, "opening another notice must grow the real body; collapsed {collapsed:?}, expanded {heights:?}");
    for before in collapsed_measured {
        for after in measured {
            assert!(
                ((*after - *before) - growth).abs() <= 1.0,
                "disclosure must grow sizing and real body equally; collapsed {collapsed:?}, expanded {heights:?}, real growth {growth}",
            );
        }
    }
    growth
}

#[test]
fn ai_models_tab_walk_follows_body_focus_and_expanded_legal_links() {
    let tmp = TempFolder::new("model-keyboard-reveal");
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.face_models_dir = Some(tmp.0.join("faces"));
    s.set_denoise_models_dir(Some(tmp.0.join("denoise")));
    let mut h = headless(s, [900.0, 560.0]);
    h.view.ctx.enable_accesskit();
    show(&mut h, "models");
    let first = "check:modelsSelect-yunet-2023mar";
    let accept = "button:modelsAcceptSelected";
    let select = h.request("ui.clickWidget", json!({"id":"button:modelsSelectRecommended"}), T);
    assert_eq!(select["ok"], true, "{select}");
    h.settle(T);
    let collapsed = model_body_heights(&h);
    let mut growth = 0.0;

    // Open both real inline notices. No link or Accept is activated.
    for id in ["button:modelsTerms-yunet-2023mar", "button:modelsTerms-rawnind-bayer-rawmakase"] {
        assert!(reveal_model_click(&mut h, id, -120.0, 20), "{id} must be reachable");
        click_revealed_model(&mut h, id, [900.0, 560.0]);
        h.settle(T);
        growth = assert_model_body_measure_grows(&h, &collapsed, growth);
    }
    assert!(reveal_model_click(&mut h, first, 120.0, 20));
    if let Some(id) = h.view.ctx.memory(|m| m.focused()) {
        h.view.ctx.memory_mut(|m| m.surrender_focus(id));
    }
    h.settle(T);
    let old = crate::control::widget_hit(&h.app, accept).unwrap().id;
    let pinned = rect(&h, accept);
    for reverse in [false, true] {
        assert_model_focus_walk(&mut h, first, accept, old, pinned, reverse);
    }
    assert_model_wheel_away(&mut h, first, accept, old, pinned);
    assert_eq!(h.app.session.ai_models_snapshot()["batch"]["state"], "idle");
    assert_eq!(h.app.session.execute("faces.models.downloads", &json!({})).unwrap()["downloads"], json!([]));
    assert_eq!(h.app.session.execute("denoise.models.downloads", &json!({})).unwrap()["downloads"], json!([]));
}

/// A registered heading can be above the actual Settings body scissor.
fn model_caption_shape(shape: &egui::Shape, inherited: egui::Rect, caption: &str) -> bool {
    if !inherited.is_positive() {
        return false;
    }
    match shape {
        egui::Shape::Text(t) => {
            let galley = t.galley.rect.translate(t.pos.to_vec2());
            let ink = t.visual_bounding_rect();
            t.galley.job.text == caption
                && galley.is_positive()
                && ink.is_positive()
                && inherited.contains_rect(galley)
                && inherited.contains_rect(ink)
        }
        egui::Shape::Vec(parts) => parts.iter().any(|part| model_caption_shape(part, inherited, caption)),
        egui::Shape::PaintChunk(parts) => parts.iter().any(|part| model_caption_shape(&part.shape, inherited.intersect(part.clip_rect), caption)),
        _ => false,
    }
}

fn model_caption_painted(h: &Headless, room: egui::Rect, caption: &str) -> bool {
    let room = room.intersect(h.view.ctx.content_rect());
    h.view.shapes.iter().any(|part| model_caption_shape(&part.shape, room.intersect(part.clip_rect), caption))
}

fn assert_face_model_landing(h: &Headless) {
    let room = model_room(h);
    let bar = crate::control::widget_rect(&h.app, "settings:modelsApprovalBar").unwrap();
    let heading = crate::control::widget_rect(&h.app, "heading:Face readings").unwrap();
    assert!(room.contains_rect(heading), "face section clipped at first arrival: {heading:?}, body {room:?}");
    assert!(model_caption_painted(h, room, "Face readings"), "face heading ink clipped");
    let detail = model_click_rect(h, "button:modelsDetails-yunet-2023mar").expect("fully reachable detector Settings");
    assert!(model_caption_painted(h, room.intersect(detail), "Settings…"), "detector Settings ink clipped");
    let hit = crate::control::widget_hit(&h.app, "button:modelsDetails-yunet-2023mar").unwrap();
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    let node = &tree.update().nodes.iter().find(|(key, _)| *key == hit.id.accesskit_id()).expect("real accessible detector action").1;
    assert_eq!(node.label(), Some("Settings…"));
    let row = crate::control::widget_rect(&h.app, "models:row:yunet-2023mar").unwrap();
    let summary = crate::control::widget_rect(&h.app, "models:summary:yunet-2023mar").unwrap();
    assert!(room.contains_rect(row) && room.contains_rect(summary), "full detector card/summary clipped");
    for caption in ["MIT · github.com", "WIDER FACE training terms unsettled; detects faces, does not identify people."] {
        assert!(model_caption_painted(h, room.intersect(summary), caption), "missing fully painted detector disclosure: {caption}");
    }
    for id in ["check:modelsSelect-yunet-2023mar", "button:modelsTerms-yunet-2023mar"] {
        assert!(model_click_rect(h, id).is_some(), "missing first detector action: {id}");
    }
    assert!(bar.bottom() <= room.top() + 0.5);
    let accept = crate::control::widget_hit(&h.app, "button:modelsAcceptSelected").unwrap();
    assert!(!accept.enabled, "deep-link is not an implicit selection");
    assert_eq!(h.app.session.ai_models_snapshot()["batch"]["state"], "idle");
}

#[test]
fn ai_models_face_deep_link_lands_complete_and_is_one_shot() {
    let tmp = TempFolder::new("face-model-deep-link");
    for size in [[1025.0, 700.0], [1280.0, 800.0], [900.0, 560.0]] {
        let mut s = lightcraft_engine::Session::new().with_fs();
        s.face_models_dir = Some(tmp.0.join("faces"));
        s.set_denoise_models_dir(Some(tmp.0.join("denoise")));
        let mut h = headless(s, size);
        h.view.ctx.enable_accesskit();
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let early = Arc::new(AtomicBool::new(true));
        let force_early = early.clone();
        h.view.ctx.on_begin_pass(
            "face landing: discard before matching paint",
            Arc::new(move |ui| {
                if ui.ctx().current_pass_index() == 0 && force_early.swap(false, Ordering::SeqCst) {
                    ui.ctx().request_discard("face landing early layout discard");
                }
            }),
        );
        let late = Arc::new(AtomicBool::new(false));
        let force_late = late.clone();
        let late_replayed = Arc::new(AtomicBool::new(false));
        let observe_late_replay = late_replayed.clone();
        h.view.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::new(4).unwrap());
        h.view.ctx.on_end_pass(
            "face landing: discard after actual row registration",
            Arc::new(move |ui| {
                let ctx = ui.ctx();
                let current = (ctx.cumulative_frame_nr(), ctx.current_pass_index());
                let drawn = ctx.data(|d| d.get_temp::<(u64, u64, usize)>(egui::Id::unique("test-face-model-row-room-drawn")));
                let discarded_id = egui::Id::unique("test-face-model-late-discarded-pass");
                if let Some((epoch, frame, pass)) = drawn
                    && (frame, pass) == current
                    && !ctx.will_discard()
                {
                    if ctx
                        .data(|d| d.get_temp::<(u64, u64, usize)>(discarded_id))
                        .is_some_and(|(old_epoch, old_frame, old_pass)| old_epoch == epoch && old_frame == frame && old_pass < pass)
                    {
                        observe_late_replay.store(true, Ordering::SeqCst);
                    }
                    if pass + 1 < ctx.options(|o| o.max_passes.get()) && force_late.swap(false, Ordering::SeqCst) {
                        ctx.data_mut(|d| d.insert_temp(discarded_id, (epoch, frame, pass)));
                        ctx.request_discard("face landing late layout discard");
                    }
                }
            }),
        );
        let open = |h: &mut Headless| {
            // Same exact app command used by the real Review face setup CTA.
            h.app.run("app.settings", json!({"tab":"models","model":"yunet-2023mar"})).unwrap();
            assert!(h.settle(T));
            for _ in 0..4 {
                h.step();
            }
        };
        open(&mut h);
        assert!(!early.load(Ordering::SeqCst), "early discarded pass must be exercised");
        assert_face_model_landing(&h);
        let bar = crate::control::widget_rect(&h.app, "settings:modelsApprovalBar").unwrap();
        click_revealed_model(&mut h, "button:modelsTerms-yunet-2023mar", size);
        assert!(h.settle(T));
        click_revealed_model(&mut h, "check:modelsSelect-yunet-2023mar", size);
        assert!(h.settle(T));
        assert!(crate::control::widget_hit(&h.app, "button:modelsAcceptSelected").unwrap().enabled);
        assert_eq!(h.app.session.ai_models_snapshot()["batch"]["state"], "idle");
        // Wheel away, then let animation fully settle. A latched reveal would
        // keep snapping the user back to the face section.
        for _ in 0..12 {
            model_wheel(&mut h, -120.0);
            h.step();
            h.step();
        }
        assert!(h.settle(T));
        assert!(!model_caption_painted(&h, model_room(&h), "Face readings"));
        assert!(same(bar, crate::control::widget_rect(&h.app, "settings:modelsApprovalBar").unwrap()));
        h.size = egui::vec2(1025.0, 700.0);
        for _ in 0..4 {
            h.step();
        }
        assert!(h.settle(T));
        assert!(!model_caption_painted(&h, model_room(&h), "Face readings"), "resize must not revive old deep link");
        // Close then issue an explicit new deep link; selection must retire
        // and the whole first section must return even from far down the page.
        // A new request while this already warm model page is open exercises
        // an actual late discarded face section before its replacement pass.
        late.store(true, Ordering::SeqCst);
        open(&mut h);
        assert!(!late.load(Ordering::SeqCst), "late discarded real model pass must be exercised");
        assert!(late_replayed.load(Ordering::SeqCst), "same host frame must repaint the real detector row and scroll body after the late discard");
        assert_face_model_landing(&h);
        assert_eq!(h.request("ui.dialog.cancel", json!({}), T)["ok"], true);
        open(&mut h);
        assert_face_model_landing(&h);
        assert_eq!(h.request("ui.dialog.cancel", json!({}), T)["ok"], true);
        h.app.run("app.settings", json!({"tab":"models","model":"yunet-2023mar"})).unwrap();
        h.app.run("app.settings", json!({"tab":"general"})).unwrap();
        assert!(h.settle(T));
        assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Settings {ref tab}) if tab=="general"));
        assert!(h.app.ai_models_ui.focus.is_none());
        assert!(crate::control::widget_hit(&h.app, "button:modelsAcceptSelected").is_none());
        let models = h.app.session.ai_models_snapshot();
        assert_eq!(models["batch"]["state"], "idle");
        assert_eq!(models["batch"]["total"], 0);
        assert!(models["rememberedApprovals"].as_array().unwrap().iter().all(|row| row["acceptedExact"] == false && row["recorded"] == false));
        assert_eq!(h.app.session.execute("faces.models.downloads", &json!({})).unwrap()["downloads"], json!([]));
        assert_eq!(h.app.session.execute("denoise.models.downloads", &json!({})).unwrap()["downloads"], json!([]));
    }
}
