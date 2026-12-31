//! Acceptance geometry for the editorial Library. These tests use the real
//! native headless UI and CPU raster, not an isolated layout helper.
use std::time::Duration;

use egui::{ColorImage, Pos2, Rect, pos2, vec2};
use lightcraft_catalog::{Flag, Op, Photo, PhotoId, Source};
use serde_json::{Value, json};

use crate::{
    LightcraftApp, Services,
    headless::Headless,
    state::{RightPanel, ViewMode},
    tests::fixtures::SyntheticLibrary,
};

const WAIT: Duration = Duration::from_secs(20);
const TITLE: &str = "Light studies";

fn ask(h: &mut Headless, method: &str, params: Value) -> Value {
    let reply = h.request(method, params, WAIT);
    assert_eq!(reply["ok"], true, "{method}: {reply}");
    assert!(h.settle(WAIT), "settling after {method}");
    reply["result"].clone()
}

fn command(h: &mut Headless, command: &str, params: Value) -> Value {
    ask(h, "engine.execute", json!({"command":command,"params":params}))
}

fn rect(h: &Headless, id: &str) -> Rect {
    crate::control::widget_rect(&h.app, id).unwrap_or_else(|| panic!("missing actual {id}"))
}

fn click(h: &mut Headless, id: &str) {
    let hit = crate::control::widget_hit(&h.app, id).expect("real control");
    assert!(hit.enabled && hit.interact_rect.is_positive(), "{id}: {hit:?}");
    assert!(crate::control::widget_target_visible(&h.view.ctx, Some(hit), hit.interact_rect.center()), "clipped {id}");
    ask(h, "ui.clickWidget", json!({"id":id}));
}

/// Twelve real authored PNGs, one real named album, one date chapter. The
/// sidebar is explicitly shown but its default width has not been resized.
fn gallery(tag: &str, theme: &str) -> (SyntheticLibrary, Headless) {
    let fixture = SyntheticLibrary::with_photos(tag, 12);
    let mut app = fixture.app();
    let mut ids: Vec<_> = app.session.catalog.photos().map(|p| p.id).collect();
    ids.sort_unstable();
    app.ui.view = ViewMode::PhotoGrid;
    app.ui.left_panel = true;
    app.ui.right = RightPanel::None;
    app.ui.thumb_size = 200.0;
    app.ui.settings.gpu = false;
    app.ui.language = crate::i18n::Locale::En;
    app.ui.follow_system_language = false;
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    command(&mut h, "view.theme", json!({"theme":theme}));
    let album = command(&mut h, "album.create", json!({"name":TITLE,"ids":ids}))["id"].as_u64().unwrap();
    command(&mut h, "library.source", json!({"kind":"album","id":album}));
    command(&mut h, "library.sort", json!({"key":"captureDate","ascending":false,"group":"month"}));
    let last = ids.last().unwrap();
    command(&mut h, "library.select", json!({"ids":[last],"active":last}));
    assert_eq!(h.app.session.visible_cloned().len(), 12);
    (fixture, h)
}

fn near(measured: f32, wanted: f32, note: &str) {
    assert!((measured - wanted).abs() <= 2.0, "{note}: measured {measured}, expected {wanted} ±2pt");
}

/// Keep the fresh width separate from an explicitly saved user width. An
/// editorial default must never silently replace a previously chosen width.
#[test]
fn library_fresh_sidebar_width_is_editorial_but_explicit_dock_width_survives() {
    let (_fixture, mut h) = gallery("library-fidelity-width", "paper");
    near(rect(&h, "panel:left_panel").width(), 224.0, "fresh visible Library sidebar");
    ask(&mut h, "ui.set", json!({"leftPanel":true,"leftWidth":310.0}));
    near(rect(&h, "panel:left_panel").width(), 310.0, "explicit dock");
    h.size = vec2(1100.0, 700.0);
    assert!(h.settle(WAIT));
    near(rect(&h, "panel:left_panel").width(), 310.0, "explicit width at compact viewport");
    h.size = vec2(1440.0, 900.0);
    assert!(h.settle(WAIT));
    near(rect(&h, "panel:left_panel").width(), 310.0, "restored explicit wide layout");
}

/// Actual painted date text must use the same left edge as the gallery, not
/// the inherited 8pt header gutter. Ignore date text outside the viewport.
fn date_ink(h: &Headless, keys: &[&str]) -> Vec<Pos2> {
    let viewport = rect(h, "grid:scroll");
    let labels: Vec<_> = keys.iter().map(|key| crate::i18n::date_group_label(key, false)).collect();
    h.view
        .painted_shapes()
        .into_iter()
        .filter_map(|shape| {
            let egui::epaint::Shape::Text(t) = shape else { return None };
            let bounds = t.visual_bounding_rect();
            (labels.iter().any(|label| label == t.galley.text()) && viewport.contains(bounds.center())).then_some(t.pos)
        })
        .collect()
}

fn assert_date_ink(h: &Headless, keys: &[&str], inset: f32) {
    let x = rect(h, "grid:scroll").left();
    let ink = date_ink(h, keys);
    assert!(!ink.is_empty(), "visible actual date text");
    for p in ink {
        near(p.x - x, inset, "date label shares the gallery left edge");
    }
}

#[test]
fn library_dates_follow_the_gallery_inset_including_the_pinned_header() {
    let (_fixture, mut h) = gallery("library-fidelity-date-inset", "paper");
    assert_date_ink(&h, &["2026-01"], 28.0);
    h.size = vec2(1100.0, 700.0);
    ask(&mut h, "ui.set", json!({"leftPanel":true,"leftWidth":240.0,"thumbSize":260.0}));
    assert_date_ink(&h, &["2026-01"], 16.0);
    let before = physical_marks(&h);
    let cursor = rect(&h, "grid:scroll").center();
    ask(&mut h, "ui.move", json!({"x":cursor.x,"y":cursor.y}));
    ask(&mut h, "ui.scroll", json!({"dy":-200.0,"source":"trackpad"}));
    assert!(h.app.grid_scroll.unwrap_or_default() > 44.0, "scroll beyond the original date header");
    assert_date_ink(&h, &["2026-01"], 16.0);
    let top = rect(&h, "grid:scroll").top();
    assert!(date_ink(&h, &["2026-01"]).iter().any(|p| (top..top + 44.0).contains(&p.y)), "pinned date is actually painted");
    assert_eq!(physical_marks(&h), before);
}

fn collection_title_ink(h: &Headless, viewport: Rect, body: Rect, left: Rect) -> Vec<Rect> {
    h.view
        .painted_shapes()
        .into_iter()
        .filter_map(|shape| {
            let egui::epaint::Shape::Text(t) = shape else { return None };
            let r = t.visual_bounding_rect();
            // The album label in the navigation sidebar is legitimate. Count
            // source titles above the gallery, including the old full-width
            // shell title painted *above* the sidebar, not the sidebar row.
            (t.galley.text() == TITLE && r.center().y < viewport.top() && (r.left() >= body.left() - 2.0 || r.center().y < left.top())).then_some(r)
        })
        .collect()
}

#[test]
fn library_title_is_painted_once_in_the_gallery_body() {
    let (_fixture, h) = gallery("library-fidelity-title", "paper");
    let body = h.app.canvas_rect.unwrap();
    let viewport = rect(&h, "grid:scroll");
    let titles = collection_title_ink(&h, viewport, body, rect(&h, "panel:left_panel"));
    assert_eq!(titles.len(), 1, "one real collection title, not shell + duplicate gallery title: {titles:?}");
    let title = rect(&h, "grid:title");
    near(title.left() - body.left(), 28.0, "wide body title inset");
    assert!(viewport.top() >= title.bottom() && title.right() <= body.right());
    assert!(titles[0].left() >= body.left() + 24.0 && titles[0].bottom() <= viewport.top());
}

/// Real AccessKit heading, not just a registered string or a second
/// accessibility label for the sidebar album. The title and count keep their
/// existing real automation IDs and the date jump remains a real button.
#[test]
fn library_title_has_one_bounded_accessible_heading_and_date_navigation() {
    let (_fixture, h) = gallery("library-fidelity-title-ax", "charcoal");
    let body = h.app.canvas_rect.unwrap();
    let viewport = rect(&h, "grid:scroll");
    let tree = h.view.accesskit.as_ref().expect("accessibility tree");
    let headings: Vec<_> =
        tree.nodes.iter().map(|(_, n)| n).filter(|n| n.role() == egui::accesskit::Role::Heading && n.label().or(n.value()) == Some(TITLE)).collect();
    assert_eq!(headings.len(), 1, "one named heading in the live window, not duplicate announcements");
    let bounds = headings[0].bounds().expect("heading has actual bounds");
    assert!(bounds.x0 >= f64::from(body.left() - 1.0) && bounds.x1 <= f64::from(body.right() + 1.0));
    assert!(bounds.y1 <= f64::from(viewport.top() + 1.0));
    let date = crate::control::widget_hit(&h.app, "grid:jump-date").expect("real date jump still present");
    assert!(date.enabled && date.interact_rect.is_positive());
    assert!(crate::control::widget_target_visible(&h.view.ctx, Some(date), date.interact_rect.center()));
}

/// Only completely painted, actual hit-target cards witness a full row;
/// prefetch registrations outside the clip cannot satisfy the assertion.
fn first_row(h: &Headless) -> Vec<Rect> {
    let clip = rect(h, "grid:scroll");
    let mut cells: Vec<_> = h
        .app
        .widgets
        .iter()
        .filter_map(|(id, r)| {
            if !id.strip_prefix("thumb:").is_some_and(|s| s.parse::<u64>().is_ok()) || !clip.expand(0.5).contains_rect(*r) {
                return None;
            }
            let hit = crate::control::widget_hit(&h.app, id)?;
            (hit.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(hit), r.center())).then_some(*r)
        })
        .collect();
    cells.sort_by(|a, b| a.top().total_cmp(&b.top()).then(a.left().total_cmp(&b.left())));
    let top = cells.first().expect("actual painted cards").top();
    cells.retain(|r| (r.top() - top).abs() <= 0.5);
    assert!(cells.len() >= 2, "fixture fills the first justified row: {cells:?}");
    cells
}

fn assert_gallery_spacing(h: &Headless, inset: f32, virtual_grid: bool) {
    let body = h.app.canvas_rect.expect("actual Library body");
    let right = if virtual_grid {
        // The virtual time rail owns its own vertical room; judge the
        // photo-side margin against its actual viewport before that rail.
        rect(h, "grid:scroll").right()
    } else {
        body.right()
    };
    let row = first_row(h);
    near(row[0].left() - body.left(), inset, "actual left photo gutter");
    near(right - row.last().unwrap().right(), inset, "actual right photo gutter");
    for pair in row.windows(2) {
        let gap = pair[1].left() - pair[0].right();
        assert!((7.5..=10.5).contains(&gap), "editorial photo gap: {gap}, {pair:?}");
    }
    for r in &row {
        assert!((r.width() / r.height() - 4.0 / 3.0).abs() < 0.03, "preserve fixture's actual 4:3 aspect: {r:?}");
    }
}

#[test]
fn library_photo_grid_has_editorial_margins_and_real_gutters_at_wide_and_compact_widths() {
    let (_fixture, mut h) = gallery("library-fidelity-gutters", "paper");
    assert_gallery_spacing(&h, 28.0, false);
    h.size = vec2(1100.0, 700.0);
    ask(&mut h, "ui.set", json!({"leftPanel":true,"leftWidth":240.0}));
    assert_gallery_spacing(&h, 16.0, false);
    h.size = vec2(1025.0, 700.0);
    assert!(h.settle(WAIT));
    assert_gallery_spacing(&h, 16.0, false);
}

fn swatch(image: &ColorImage, p: Pos2, expected: [u8; 3], name: &str) {
    let (x, y) = (p.x.round() as usize, p.y.round() as usize);
    assert!(x > 0 && y > 0 && x + 1 < image.size[0] && y + 1 < image.size[1], "sample inside actual raster");
    let mut pass = 0;
    for yy in y - 1..=y + 1 {
        for xx in x - 1..=x + 1 {
            let got = image.pixels[yy * image.size[0] + xx].to_array();
            if got[..3].iter().zip(expected).all(|(g, e)| g.abs_diff(e) <= 2) {
                pass += 1;
            }
        }
    }
    assert!(pass >= 7, "{name}: expected {expected:?}, actual center {:?} ({pass}/9)", image.pixels[y * image.size[0] + x]);
}

fn assert_gallery_palette(h: &Headless, chrome: [u8; 3], background: [u8; 3]) {
    let body = h.app.canvas_rect.unwrap();
    let side = rect(h, "panel:left_panel");
    let title = rect(h, "grid:title");
    let first = first_row(h)[0];
    // Empty, content-independent raster spots outside text/photos and
    // borders. They are sampled in the real final frame, not by reading the
    // token values back. Do not recolor the actual photographic image.
    let image = h.paint();
    swatch(&image, pos2(5.0, 5.0), chrome, "toolbar chrome");
    swatch(&image, pos2(side.left() + 5.0, side.top() + 18.0), chrome, "sidebar chrome");
    swatch(&image, pos2(h.size.x - 6.0, h.size.y - 8.0), chrome, "footer chrome");
    swatch(&image, pos2(body.left() + 8.0, title.center().y), background, "collection heading background");
    swatch(&image, pos2(body.left() + 2.0, first.center().y), background, "photo grid margin");
}

#[test]
fn library_paper_and_charcoal_chrome_match_the_scoped_editorial_palette_in_actual_pixels() {
    let (_fixture, mut h) = gallery("library-fidelity-palette", "paper");
    assert_gallery_palette(&h, [235, 232, 225], [246, 244, 239]);
    command(&mut h, "view.theme", json!({"theme":"charcoal"}));
    assert_gallery_palette(&h, [35, 35, 35], [21, 21, 21]);
}

fn physical_marks(h: &Headless) -> Vec<(PhotoId, Flag, u8, Option<lightcraft_catalog::ColorLabel>, bool)> {
    let mut marks: Vec<_> = h.app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label, p.deleted)).collect();
    marks.sort_unstable_by_key(|m| m.0);
    marks
}

fn same_library_state(before: &Value, after: &Value) {
    for key in ["source", "libraryFolder", "filter", "sort", "selection", "visibleCount", "undo", "redo"] {
        assert_eq!(before[key], after[key], "workspace route changed {key}");
    }
}

#[test]
fn editorial_library_develop_return_preserves_real_viewport_source_and_decisions() {
    let (_fixture, mut h) = gallery("library-fidelity-roundtrip", "paper");
    let before = h.app.run("library.state", json!({})).unwrap();
    let marks = physical_marks(&h);
    let viewport = rect(&h, "grid:scroll");
    let active = h.app.session.selection.active.unwrap();
    let name = format!("thumb:{}", active.0);
    let active_rect = rect(&h, &name);
    assert!(active_rect.intersects(viewport));
    click(&mut h, "workspace:develop");
    assert_eq!(h.app.ui.workstation(), crate::state::Workstation::Develop);
    assert!(crate::control::widget_rect(&h.app, "panel:right_panel").is_some());
    click(&mut h, "lens:grid");
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
    assert_eq!(h.app.ui.workstation(), crate::state::Workstation::Library);
    assert!(crate::control::widget_rect(&h.app, "panel:right_panel").is_none());
    let returned = rect(&h, "grid:scroll");
    assert!((returned.min - viewport.min).length() <= 1.0 && (returned.max - viewport.max).length() <= 1.0);
    let restored = rect(&h, &name);
    assert!((restored.min - active_rect.min).length() <= 1.0 && (restored.max - active_rect.max).length() <= 1.0);
    same_library_state(&before, &h.app.run("library.state", json!({})).unwrap());
    assert_eq!(physical_marks(&h), marks);
}

/// Authored metadata only for the 5k path. This tests actual viewport
/// geometry, not photo rendering or the performance of real photo I/O.
fn virtual_gallery() -> Headless {
    let mut session = lightcraft_engine::Session::new();
    let ops = (1_u64..=5000)
        .map(|i| {
            let name = format!("fidelity-{i:06}.jpg");
            let mut p = Photo::new(
                PhotoId(i),
                Source::File { path: format!("/teststrip-authored-fidelity/{name}") },
                &name,
                "JPEG",
                1200,
                900,
                "2026-01-01T00:00:00",
            );
            p.captured = Some(format!("2026-{:02}-{:02}T10:{:02}:00", 1 + (i / 2400) % 12, 1 + (i / 100) % 28, i % 60));
            Op::AddPhoto { photo: Box::new(p) }
        })
        .collect();
    session.commit("Authored 5k gallery metadata", Op::Batch { ops }).unwrap();
    session.sort.key = lightcraft_catalog::SortKey::CaptureDate;
    session.sort.group = lightcraft_catalog::GroupBy::Month;
    let mut app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
    app.ui.view = ViewMode::PhotoGrid;
    app.ui.left_panel = false;
    app.ui.right = RightPanel::None;
    app.ui.settings.gpu = false;
    app.ui.thumb_size = 180.0;
    app.ui.language = crate::i18n::Locale::En;
    app.ui.follow_system_language = false;
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    assert!(h.step_until(WAIT, |h| crate::control::widget_rect(&h.app, "slider:grid-time-rail").is_some()));
    h.step();
    h
}

#[test]
fn virtual_library_uses_the_same_photo_gutters_and_remains_bounded() {
    let mut h = virtual_gallery();
    let (generation, ids) = h.app.session.visible_shared();
    assert_eq!(ids.len(), 5000);
    assert!(h.app.caches.grid_stats.photos_read < 5000, "bounded initial layout");
    assert_gallery_spacing(&h, 28.0, true);
    assert_date_ink(&h, &["2026-01", "2026-02", "2026-03"], 28.0);
    let reads = h.app.caches.grid_stats.photos_read;
    h.size = vec2(1100.0, 700.0);
    for _ in 0..4 {
        h.step();
    }
    assert_gallery_spacing(&h, 16.0, true);
    assert_date_ink(&h, &["2026-01", "2026-02", "2026-03"], 16.0);
    assert!(h.app.caches.grid_stats.photos_read - reads < 5000, "resize does not read the whole catalog");
    assert_eq!(h.app.session.visible_shared().0, generation);
    let visits = h.app.caches.grid_stats.cells_visited;
    let builds = h.app.caches.grid_stats.layout_builds;
    for _ in 0..3 {
        h.step();
    }
    assert!(h.app.caches.grid_stats.cells_visited - visits < 1500, "bounded viewport visit count");
    assert_eq!(h.app.caches.grid_stats.layout_builds, builds, "warm layout is reused");
}

#[test]
fn editorial_title_subtitle_and_caption_have_actual_distinct_painted_rows() {
    let (_fixture, h) = gallery("editorial-real-caption", "paper");
    let title = rect(&h, "grid:title");
    let count = rect(&h, "grid:count");
    assert!(title.bottom() < count.top(), "two distinct lines: {title:?} {count:?}");
    near(title.left(), count.left(), "subtitle shares title left edge");
    let text_bounds = |text: &str, box_rect: Rect| {
        h.view
            .painted_shapes()
            .into_iter()
            .find_map(|shape| {
                let egui::epaint::Shape::Text(t) = shape else { return None };
                let ink = t.visual_bounding_rect();
                (t.galley.text() == text && box_rect.contains(ink.center())).then_some(ink)
            })
            .expect("actual body title/subtitle ink")
    };
    let title_ink = text_bounds(TITLE, title);
    let count_ink = text_bounds("12 photographs · 12 original files", count);
    assert!(title_ink.bottom() < count_ink.top(), "title and subtitle ink must not overlap: {title_ink:?} {count_ink:?}");
    let viewport = rect(&h, "grid:scroll");
    let id = h
        .app
        .session
        .catalog
        .photos()
        .find(|p| {
            let name = format!("grid:caption:{}", p.id.0);
            crate::control::widget_rect(&h.app, &name).is_some_and(|r| viewport.contains_rect(r))
        })
        .expect("actual caption on screen")
        .id;
    let photo = h.app.session.catalog.photo(id).unwrap();
    let caption = rect(&h, &format!("grid:caption:{}", id.0));
    let image = rect(&h, &format!("thumb:{}", id.0));
    assert!(caption.top() >= image.bottom() + 1.0 && caption.bottom() > caption.top());
    let stem = photo.file_name.rsplit_once('.').map_or(photo.file_name.as_str(), |(s, _)| s);
    assert!(
        h.view.painted_shapes().into_iter().any(|shape| {
            let egui::epaint::Shape::Text(t) = shape else {
                return false;
            };
            t.galley.text() == stem && caption.expand(1.0).contains(t.visual_bounding_rect().center())
        }),
        "actual filename ink below the image"
    );
}

#[test]
fn compact_editorial_account_has_one_visible_count_and_exact_accessible_details() {
    let (_fixture, mut h) = gallery("library-compact-one-account", "paper");
    let before = physical_marks(&h);
    let account = command(&mut h, "library.account", json!({}));
    let details =
        format!("{} photos · {} stacks · {} picks · {} rejects", account["photos"], account["stacks"], account["picked"], account["rejected"]);
    for width in [1100.0, 1025.0] {
        h.size = vec2(width, 700.0);
        assert!(h.step_until(WAIT, |h| {
            has_ink(h, "12 photographs · 12 original files")
                && crate::control::widget_hit(&h.app, "grid:review-collection").is_some_and(|hit| hit.enabled)
        }));
        h.step();
        assert!(!has_ink(&h, "12 photos"), "body owns the visible source account at {width}");
        assert!(!has_ink(&h, "12 undecided"), "the existing Review route replaces the duplicate account action");
        assert!(crate::control::widget_hit(&h.app, "workspace:info").is_none());
        assert!(crate::control::widget_hit(&h.app, "workspace:keywords").is_none());
        assert!(crate::control::widget_hit(&h.app, "icon:libraryControls").is_some_and(|hit| hit.enabled));
        let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("actual AccessKit tree");
        assert!(
            tree.update().nodes.iter().any(|(_, node)| {
                node.label().or(node.value()).is_some_and(|label| label == "12 photographs · 12 original files")
                    && node.description().is_some_and(|description| description.contains(&details))
            }),
            "the body count retains the full exact source summary on accessibility at {width}"
        );
    }
    assert_eq!(physical_marks(&h), before);
    // Expanded controls were requested explicitly: their account remains visible.
    command(&mut h, "view.libraryControls", json!({}));
    assert!(h.step_until(WAIT, |h| has_ink(h, "12 photos")));
    command(&mut h, "view.libraryControls", json!({}));
    // Too little predicted body room may use the older narrow header.
    ask(&mut h, "ui.set", json!({"leftPanel":true,"leftWidth":470.0}));
    assert!(h.step_until(WAIT, |h| has_ink(h, "12 photos")));
    assert!(crate::control::widget_hit(&h.app, "account:cull").is_some_and(|hit| hit.enabled));
    assert_eq!(physical_marks(&h), before);
}

#[test]
fn compact_filtered_account_keeps_the_actual_clear_hidden_action() {
    let (_fixture, mut h) = gallery("library-compact-filtered-account", "paper");
    let before = physical_marks(&h);
    h.size = vec2(1100.0, 700.0);
    command(&mut h, "library.filter", json!({"rating":5}));
    assert!(h.step_until(WAIT, |h| {
        has_ink(h, "0 shown · 12 photographs · 12 original files in source")
            && crate::control::widget_hit(&h.app, "grid:scope").is_some_and(|hit| hit.enabled)
    }));
    assert!(h.app.session.visible_cloned().is_empty());
    assert!(!has_ink(&h, "12 photos"));
    click(&mut h, "grid:scope");
    click(&mut h, "grid:scope-clear");
    assert_eq!(h.app.session.visible_cloned().len(), 12);
    assert_eq!(physical_marks(&h), before);
}

/// Native painted text, not model text or a registered geometry name.
fn has_ink(h: &Headless, text: &str) -> bool {
    h.view.painted_shapes().into_iter().any(|shape| {
        let egui::epaint::Shape::Text(t) = shape else {
            return false;
        };
        t.galley.text() == text && h.view.ctx.content_rect().contains(t.visual_bounding_rect().center())
    })
}

fn assert_editorial_source_controls(h: &mut Headless) {
    let physical = physical_marks(h);
    assert!(h.step_until(WAIT, |h| has_ink(h, "12 photographs · 12 original files")));
    assert!(has_ink(h, "COLLECTION"));
    let scope = rect(h, "grid:scope");
    let filters = rect(h, "grid:filters");
    let review = rect(h, "grid:review-collection");
    assert!(scope.right() < filters.left() && filters.right() < review.left());
    assert!(scope.height() >= 34.0 && filters.height() >= 34.0 && review.height() >= 34.0);
    // Actual registered native hit rectangles, not independent design boxes.
    near(scope.width(), 136.0, "editorial scope action");
    near(filters.width(), 104.0, "editorial filter action");
    near(review.width(), 204.0, "editorial review action");
    near(filters.left() - scope.right(), 10.0, "scope/filter gap");
    near(review.left() - filters.right(), 10.0, "filter/review gap");
    let tree = h.view.accesskit.as_ref().expect("actual native accessibility tree");
    for label in ["All photographs", "Filters", "Review collection"] {
        assert!(
            tree.nodes.iter().any(|(_, node)| node.role() == egui::accesskit::Role::Button && node.label().or(node.value()) == Some(label)),
            "actual keyboard-accessible body control {label}"
        );
    }
    // The scope dropdown owns an actual filter command, not merely a
    // decorative copy of the mock's selection. No flag/file changes.
    command(h, "library.filter", json!({"flag":"pick"}));
    assert!(h.app.session.visible_cloned().is_empty());
    click(h, "grid:scope");
    assert!(h.step_until(WAIT, |h| crate::control::widget_hit(&h.app, "grid:scope-clear").is_some()));
    click(h, "grid:scope-clear");
    assert_eq!(h.app.session.filter, Default::default());
    assert_eq!(h.app.session.visible_cloned().len(), 12);
    assert_eq!(physical_marks(h), physical);
    let initially_open = h.app.ui.filter_bar;
    click(h, "grid:filters");
    assert_eq!(h.app.ui.filter_bar, !initially_open);
    click(h, "grid:filters");
    assert_eq!(h.app.ui.filter_bar, initially_open);
    assert_eq!(physical_marks(h), physical);
}

#[test]
fn editorial_source_count_and_review_card_use_the_actual_source_and_staged_photo() {
    let (_fixture, mut h) = gallery("editorial-source-resume", "paper");
    assert_editorial_source_controls(&mut h);
    let selection = h.app.session.selection.clone();
    click(&mut h, "grid:review-collection");
    assert_eq!(h.app.ui.view, ViewMode::Cull);
    if crate::control::widget_hit(&h.app, "cull:start").is_some() {
        click(&mut h, "cull:start");
    }
    assert!(h.step_until(WAIT, |h| crate::control::widget_hit(&h.app, "cull:keep").is_some()));
    let run = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!(run.run().counts().photos, 12);
    assert!(serde_json::from_str::<Value>(run.source_key()).unwrap().get("source").is_some());
    assert_eq!(h.app.session.selection, selection, "collection route never replaces selection with ids");
    click(&mut h, "cull:keep");
    let run = h.app.session.cull_run.as_ref().unwrap();
    let serial = run.serial;
    let staged = run.staged().unwrap();
    let counts = run.run().counts();
    let detail = format!("{} of {} photographs decided · {} left", counts.photos - counts.to_go(), counts.photos, counts.to_go());
    click(&mut h, "lens:grid");
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
    let preview = format!("grid:resume-photo:{staged}");
    assert!(
        h.step_until(WAIT, |h| has_ink(h, &detail) && crate::control::widget_rect(&h.app, &preview).is_some()),
        "real staged texture and progress"
    );
    assert!(h.app.renderer.thumb(PhotoId(staged)).is_some());
    assert!(has_ink(&h, "PICK UP WHERE YOU LEFT OFF"));
    let r = rect(&h, &preview);
    assert!(r.width() <= 90.5 && r.height() <= 60.5 && r.is_positive());
    assert!(r.right() < rect(&h, "grid:resume").left());
    let physical = physical_marks(&h);
    click(&mut h, "grid:resume");
    assert_eq!(h.app.ui.view, ViewMode::Cull);
    let resumed = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!(resumed.serial, serial);
    assert_eq!(resumed.staged(), Some(staged));
    assert_eq!(physical_marks(&h), physical);
}

#[test]
fn editorial_date_count_does_not_mistake_collapsed_cards_for_photographs() {
    let (_fixture, mut h) = gallery("editorial-date-exposure-count", "charcoal");
    let mut ids: Vec<_> = h.app.session.catalog.photos().map(|p| p.id).collect();
    ids.sort_unstable();
    command(&mut h, "stack.group", json!({"ids": &ids[0..3], "top":ids[0], "collapsed":true}));
    let physical = physical_marks(&h);
    // Editorial columns intentionally omit only the leading visual separator;
    // the real count and group are unchanged in both the ink and full AX name.
    let expected = "12 photographs · 1 group";
    assert!(h.step_until(WAIT, |h| has_ink(h, expected)), "date count must reflect the real members and group");
    let hit = crate::control::widget_hit(&h.app, "group:2026-01").expect("real group header");
    let id = hit.id.accesskit_id();
    let tree =
        craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("actual native accessibility tree");
    assert!(
        tree.update()
            .nodes
            .iter()
            .any(|(key, node)| *key == id && node.label().or(node.value()).is_some_and(|label| label.contains("· 12 photographs · 1 group"))),
        "the accessible group header preserves the exact real exposure and stack count"
    );
    assert!(h.app.session.visible_layout_shared().1.len() < 12);
    assert_eq!(physical_marks(&h), physical);
}

#[test]
fn wide_editorial_ink_is_display_serif_and_exact_date_action_is_in_the_footer() {
    let (_fixture, mut h) = gallery("library-editorial-ink-and-calendar", "paper");
    let jump = rect(&h, "grid:jump-date");
    let viewport = rect(&h, "grid:scroll");
    assert!(jump.top() >= viewport.bottom() - 1.0 && jump.height() >= 48.0, "calendar belongs to the actual timeline");
    let hit = crate::control::widget_hit(&h.app, "grid:jump-date").expect("real date control");
    assert!(hit.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(hit), jump.center()));
    let accent = crate::theme::ShellPalette::current(&h.view.ctx).accent;
    let text: Vec<_> =
        h.view.painted_shapes().into_iter().filter_map(|shape| if let egui::epaint::Shape::Text(t) = shape { Some(t) } else { None }).collect();
    let title =
        text.iter().find(|t| t.galley.text() == TITLE && t.visual_bounding_rect().center().x > viewport.left()).expect("actual collection title ink");
    assert!(title.galley.job.sections.iter().any(|s| s.format.font_id.size >= 48.0), "editorial display title uses full-size light serif");
    let date = text.iter().find(|t| t.galley.text() == "Review this date →").expect("actual date CTA ink");
    assert_eq!(date.override_text_color.unwrap_or(date.fallback_color), accent, "date action uses the same editorial accent");
    assert!(date.visual_bounding_rect().right() <= viewport.right() - 24.0);
    let before = physical_marks(&h);
    let selection = h.app.session.selection.clone();
    click(&mut h, "grid:review-date:2026-01");
    assert_eq!(h.app.ui.view, ViewMode::Cull);
    let state = h.app.run("cull.state", json!({})).unwrap();
    assert_eq!(state["counts"]["photos"], 12, "real date action freezes the actual chapter");
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(physical_marks(&h), before);
}

/// Real authored pixels: sacrificial red/blue edge strips and one 40×40
/// cyan square. The outer strip disappears only in Fill, while the square
/// remains geometrically square in both views (UV crop, never stretch).
fn fill_fixture() -> SyntheticLibrary {
    let lib = SyntheticLibrary::with_dimensions("library-bounded-preview-fill", 4, [160, 100]);
    let data: Vec<[u8; 4]> = (0..160 * 100)
        .map(|i| {
            let (x, y) = (i % 160, i / 160);
            if x < 8 {
                [230, 25, 25, 255]
            } else if x >= 152 {
                [25, 25, 230, 255]
            } else if (60..100).contains(&x) && (30..70).contains(&y) {
                [25, 225, 225, 255]
            } else {
                [30, 145, 40, 255]
            }
        })
        .collect();
    for (i, path) in lib.paths().iter().enumerate() {
        let mut unique = data.clone();
        unique[0][0] = 220 + i as u8;
        let img = lightcraft_raster::Rgba8 { width: 160, height: 100, data: unique };
        let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        std::fs::write(path, &png).unwrap();
    }
    lib
}

fn rgb_at(image: &ColorImage, p: Pos2) -> [u8; 4] {
    image.pixels[p.y.round() as usize * image.size[0] + p.x.round() as usize].to_array()
}

fn assert_square_marker(image: &ColorImage, card: Rect) {
    let cyan = |p: Pos2| {
        let [r, g, b, _] = rgb_at(image, p);
        g > r.saturating_add(70) && b > r.saturating_add(70)
    };
    let h = ((card.left().ceil() as i32)..(card.right().floor() as i32)).filter(|x| cyan(pos2(*x as f32, card.center().y))).count();
    let v = ((card.top().ceil() as i32)..(card.bottom().floor() as i32)).filter(|y| cyan(pos2(card.center().x, *y as f32))).count();
    assert!(h > 10 && v > 10 && h.abs_diff(v) <= 3, "actual cyan marker must stay square, got {h}×{v}");
}

#[test]
fn editorial_fill_is_a_real_bounded_preview_crop_and_fit_switch_restores_the_edges() {
    let lib = fill_fixture();
    let mut app = lib.on_disk_app();
    app.ui.view = ViewMode::PhotoGrid;
    app.ui.left_panel = true;
    app.ui.right = RightPanel::None;
    app.ui.settings.gpu = false;
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    let id = h.app.session.visible_cloned()[0];
    let before = physical_marks(&h);
    let selection = h.app.session.selection.clone();
    let crop = h.app.session.catalog.photo(id).unwrap().develop.crop.geometry.rect;
    let history = h.app.session.catalog.photo(id).unwrap().history.len();
    let filled = format!("grid:filled:{}", id.0);
    assert!(
        h.step_until(WAIT, |h| h.app.renderer.thumb(id).is_some() && crate::control::widget_rect(&h.app, &filled).is_some()),
        "actual decoded preview center-fill"
    );
    let card = rect(&h, &filled);
    assert!((card.width() / card.height() - 4.0 / 3.0).abs() < 0.01);
    let image = h.paint();
    let left = rgb_at(&image, pos2(card.left() + card.width() * 0.025, card.center().y));
    let right = rgb_at(&image, pos2(card.right() - card.width() * 0.025, card.center().y));
    assert!(left[1] > left[0] && right[1] > right[2], "Fill removes only the authored extreme edge strips");
    assert_square_marker(&image, card);

    click(&mut h, "icon:viewOptions");
    click(&mut h, "grid:framing-fit");
    let cell = format!("thumb:{}", id.0);
    assert!(h.step_until(WAIT, |h| crate::control::widget_rect(&h.app, &filled).is_none()
        && crate::control::widget_rect(&h.app, &cell).is_some_and(|r| (r.width() / r.height() - 1.6).abs() < 0.01)));
    let card = rect(&h, &cell);
    let image = h.paint();
    let left = rgb_at(&image, pos2(card.left() + card.width() * 0.025, card.center().y));
    let right = rgb_at(&image, pos2(card.right() - card.width() * 0.025, card.center().y));
    assert!(left[0] > left[1].saturating_add(70) && right[2] > right[1].saturating_add(70), "Fit restores both real source edges");
    assert_square_marker(&image, card);
    assert_eq!(physical_marks(&h), before);
    assert_eq!(h.app.session.selection, selection);
    let photo = h.app.session.catalog.photo(id).unwrap();
    assert_eq!(photo.develop.crop.geometry.rect, crop);
    assert_eq!(photo.history.len(), history);
}

fn assert_compact_shell_controls(h: &Headless, body: Rect, width: f32) {
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    let tree = tree.update();
    let mut rects = Vec::new();
    for (id, label) in [
        ("grid:scope", "All photographs"),
        ("grid:filters", "Filters"),
        ("grid:review-collection", "Review collection"),
        ("grid:resume", "Resume review"),
        ("icon:libraryControls", "Show extra Library controls"),
        ("grid:jump-date", "Jump to date"),
    ] {
        let hit = crate::control::widget_hit(&h.app, id).unwrap_or_else(|| panic!("missing {id} at {width}"));
        let r = hit.interact_rect;
        assert!(hit.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(hit), r.center()), "clipped {id}: {r:?}");
        assert!(body.expand(1.0).contains_rect(r), "{id} outside body");
        let node = &tree.nodes.iter().find(|(node, _)| *node == hit.id.accesskit_id()).expect("actual native AX node").1;
        assert_eq!(node.label(), Some(label), "{id}");
        rects.push(r);
    }
    for (i, a) in rects.iter().enumerate() {
        for b in &rects[i + 1..] {
            assert!(!a.intersect(*b).is_positive(), "overlapping live controls at {width}: {a:?} {b:?}");
        }
    }
    for id in ["workspace:info", "workspace:keywords", "flag:pick", "button:copySettings", "icon:filter"] {
        assert!(crate::control::widget_rect(&h.app, id).is_none(), "duplicate {id} at {width}");
    }
}

/// The same ordinary saved sitting must retain an editorial gallery on
/// either side of the 1240pt typography breakpoint. These are actual live
/// hit rectangles and actual native access nodes, not proposed geometry.
#[test]
fn compact_library_keeps_saved_review_and_one_continuous_editorial_shell() {
    let (_fixture, mut h) = gallery("compact-shell-saved-review", "paper");
    click(&mut h, "grid:review-collection");
    if crate::control::widget_hit(&h.app, "cull:start").is_some() {
        click(&mut h, "cull:start");
    }
    assert!(h.step_until(WAIT, |h| crate::control::widget_hit(&h.app, "cull:keep").is_some()));
    click(&mut h, "cull:keep");
    let run = h.app.session.cull_run.as_ref().unwrap();
    let (serial, staged) = (run.serial, run.staged());
    click(&mut h, "lens:grid");
    let saved = h.app.session.selection.clone();
    let marks = physical_marks(&h);
    let mut previous: Option<f32> = None;
    for (width, height) in [(1025.0, 800.0), (1024.0, 700.0), (1239.0, 800.0), (1240.0, 800.0), (1600.0, 1000.0)] {
        h.size = vec2(width, height);
        assert!(h.settle(WAIT));
        let body = h.app.canvas_rect.unwrap();
        let viewport = rect(&h, "grid:scroll");
        near(body.top(), 60.0, "one quiet title row");
        assert!(viewport.height() >= height - 340.0, "{width}: {viewport:?}");
        if width == 1240.0 {
            assert!((viewport.height() - previous.unwrap_or_default()).abs() <= 8.0, "1240pt must not change gallery height by more than 8pt");
        }
        previous = Some(viewport.height());
        // The saved Review card legitimately repeats the collection name.
        // Classify the actual ink by its registered card, not by text alone.
        let card = rect(&h, "grid:resume-card");
        let title = rect(&h, "grid:title");
        let titles = collection_title_ink(&h, viewport, body, rect(&h, "panel:left_panel"));
        let (resume_titles, header_titles): (Vec<_>, Vec<_>) = titles.into_iter().partition(|r| card.contains_rect(*r));
        assert_eq!(resume_titles.len(), 1, "one real saved Review card title at {width}: {resume_titles:?}");
        assert_eq!(header_titles.len(), 1, "one real collection heading at {width}: {header_titles:?}");
        assert!(title.expand(1.0).contains_rect(header_titles[0]), "the header title has its real registered geometry at {width}");
        assert_compact_shell_controls(&h, body, width);
        assert_eq!(h.app.session.selection, saved);
        assert_eq!(physical_marks(&h), marks);
        assert_eq!(h.app.session.cull_run.as_ref().unwrap().serial, serial);
        assert_eq!(h.app.session.cull_run.as_ref().unwrap().staged(), staged);
    }
    // Still the same explicit saved run, including the staged exposure.
    h.size = vec2(1025.0, 800.0);
    assert!(h.settle(WAIT));
    click(&mut h, "grid:resume");
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().serial, serial);
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().staged(), staged);
    assert_eq!(physical_marks(&h), marks);
}

#[test]
fn compact_library_keeps_filter_focus_scroll_and_explicit_extra_controls() {
    let (_fixture, mut h) = gallery("compact-shell-actions", "charcoal");
    h.size = vec2(1025.0, 800.0);
    assert!(h.settle(WAIT));
    let before = physical_marks(&h);
    // Scope clear replaces the hidden legacy account action.
    command(&mut h, "library.filter", json!({"rating":5}));
    assert!(h.app.session.visible_cloned().is_empty());
    click(&mut h, "grid:scope");
    click(&mut h, "grid:scope-clear");
    assert_eq!(h.app.session.filter, Default::default());
    assert_eq!(h.app.session.visible_cloned().len(), 12);
    click(&mut h, "grid:filters");
    assert!(h.app.ui.filter_bar);
    let hit = crate::control::widget_hit(&h.app, "grid:filters").unwrap();
    let access = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    let tree = access.update();
    let node = &tree.nodes.iter().find(|(id, _)| *id == hit.id.accesskit_id()).unwrap().1;
    assert_eq!(node.toggled(), Some(egui::accesskit::Toggled::True));
    click(&mut h, "grid:filters");
    assert!(!h.app.ui.filter_bar);
    click(&mut h, "icon:libraryControls");
    for id in ["workspace:info", "workspace:keywords", "flag:pick"] {
        assert!(crate::control::widget_hit(&h.app, id).is_some(), "explicit controls retain {id}");
    }
    // The unchanged 1025pt legacy bottom bar omits Copy before the
    // rating/flag pill when the side groups leave insufficient room. The
    // real Edit menu must still own both copy actions with an active photo.
    assert!(crate::control::widget_hit(&h.app, "button:copySettings").is_none());
    // The filter exercise may leave no active photo; explicitly select the
    // witness for the independent Copy Settings route before its state check.
    let active = h.app.session.visible_cloned()[0];
    command(&mut h, "library.select", json!({"ids":[active],"active":active}));
    let selection = h.app.session.selection.clone();
    let clipboard = h.app.session.clipboard.clone();
    let groups = h.app.session.copy_groups.clone();
    assert_eq!(h.app.session.active(), Some(active));
    let history = h.app.session.catalog.photo(active).unwrap().history.len();
    click(&mut h, "menu:Edit");
    for id in ["menuitem:develop.copy", "menuitem:dialog.copySettings"] {
        let hit = crate::control::widget_hit(&h.app, id).expect("real Edit menu copy route");
        assert!(hit.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(hit), hit.interact_rect.center()), "{id}");
    }
    click(&mut h, "menuitem:dialog.copySettings");
    assert!(matches!(h.app.ui.dialog.as_ref(), Some(crate::state::Dialog::CopySettings { .. })));
    click(&mut h, "button:dialogCancel");
    assert!(h.app.ui.dialog.is_none());
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(h.app.session.clipboard, clipboard);
    assert_eq!(h.app.session.copy_groups, groups);
    assert_eq!(h.app.session.catalog.photo(active).unwrap().history.len(), history);
    assert_eq!(physical_marks(&h), before);
    command(&mut h, "view.libraryControls", json!({}));
    assert!(crate::control::widget_rect(&h.app, "flag:pick").is_none());
    // Existing keyboard alternatives remain actual routes from compact chrome.
    let active = h.app.session.visible_cloned()[0];
    command(&mut h, "library.select", json!({"ids":[active],"active":active}));
    ask(&mut h, "ui.key", json!({"key":"3","cmd":true}));
    assert_eq!(h.app.ui.view, ViewMode::Detail);
    ask(&mut h, "ui.key", json!({"key":"2","cmd":true}));
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
    // The gallery continues to scroll, rather than replacing source/selection.
    let selection = h.app.session.selection.clone();
    ask(&mut h, "ui.set", json!({"thumbSize":320.0}));
    let cursor = rect(&h, "grid:scroll").center();
    ask(&mut h, "ui.move", json!({"x":cursor.x,"y":cursor.y}));
    ask(&mut h, "ui.scroll", json!({"dy":-240.0,"source":"trackpad"}));
    assert!(h.app.grid_scroll.unwrap_or_default() > 10.0);
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(physical_marks(&h), before);
}

#[test]
fn compact_library_resize_does_not_transfer_a_held_header_press() {
    let (_fixture, mut h) = gallery("compact-header-held-press", "paper");
    h.size = vec2(1239.0, 800.0);
    assert!(h.settle(WAIT));
    let marks = physical_marks(&h);
    let old = rect(&h, "grid:filters").center();
    h.events.push(egui::Event::PointerMoved(old));
    h.step();
    h.events.push(egui::Event::PointerButton { pos: old, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    h.size = vec2(1240.0, 800.0);
    h.step();
    let new = rect(&h, "grid:review-collection").center();
    h.events.push(egui::Event::PointerMoved(new));
    h.events.push(egui::Event::PointerButton { pos: new, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.step();
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
    assert!(!h.app.ui.filter_bar);
    assert_eq!(physical_marks(&h), marks);
}

fn assert_translated_title_targets(h: &Headless, lang: &str) {
    let mut hits = Vec::new();
    for (id, label) in [
        ("lens:grid", "Library"),
        ("lens:cull", "Review"),
        ("workspace:develop", "Develop"),
        ("archive:open", "Archive"),
        ("icon:import", "Add photos"),
        ("grid:filters", "Filters"),
        ("grid:review-collection", "Review collection"),
    ] {
        let hit = crate::control::widget_hit(&h.app, id).expect("real translated control");
        let r = hit.interact_rect;
        assert!(h.view.ctx.content_rect().contains_rect(r) && r.width() >= 32.0 && r.height() >= 32.0, "{id}: {r:?}");
        let access = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
        let tree = access.update();
        let node = &tree.nodes.iter().find(|(node, _)| *node == hit.id.accesskit_id()).unwrap().1;
        assert_eq!(node.label(), Some(crate::i18n::tr(label)), "{id}");
        hits.push(r);
    }
    for (i, a) in hits.iter().enumerate() {
        for b in &hits[i + 1..] {
            assert!(!a.intersect(*b).is_positive(), "{lang}: {a:?} {b:?}");
        }
    }
}

/// The compact owner must keep a real Filter even when the dock consumes
/// one extra point and forces the older shell. Translated/shortened labels
/// are a display adaptation only, never a change of action or selection.
#[test]
fn compact_library_dock_boundary_preserves_open_filter_and_native_title_geometry() {
    let (_fixture, mut h) = gallery("compact-shell-dock-threshold", "paper");
    h.size = vec2(1025.0, 800.0);
    assert!(h.settle(WAIT));
    let before = physical_marks(&h);
    let selection = h.app.session.selection.clone();
    click(&mut h, "grid:filters");
    assert!(h.app.ui.filter_bar);
    for (dock_width, quiet) in [(257.0, true), (258.0, false), (257.0, true)] {
        ask(&mut h, "ui.set", json!({"leftPanel":true,"leftWidth":dock_width}));
        near(h.app.ui.left_width, dock_width, "explicit dock width");
        assert_eq!(crate::panels::topbar::library_reference(&h.app, &h.view.ctx), quiet);
        assert!(h.app.ui.filter_bar);
        let (live, retired) = if quiet { ("grid:filters", "icon:filter") } else { ("icon:filter", "grid:filters") };
        let hit = crate::control::widget_hit(&h.app, live).expect("actual direct Filter");
        assert!(hit.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(hit), hit.interact_rect.center()));
        assert!(crate::control::widget_rect(&h.app, retired).is_none());
    }
    // Exercise the smaller integrated titlebar slot and real translations
    // in native headless UI, not a claim about a Mac desktop screenshot.
    h.app.integrated_titlebar = true;
    for lang in ["de", "fi"] {
        ask(&mut h, "ui.set", json!({"language":lang}));
        assert_translated_title_targets(&h, lang);
        assert!(h.app.ui.filter_bar);
    }
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(physical_marks(&h), before);
}

fn short_saved_review(h: &mut Headless) {
    click(h, "grid:review-collection");
    if crate::control::widget_hit(&h.app, "cull:start").is_some() {
        click(h, "cull:start");
    }
    assert!(h.step_until(WAIT, |h| crate::control::widget_hit(&h.app, "cull:keep").is_some()));
    click(h, "cull:keep");
    click(h, "lens:grid");
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
}

fn assert_saved_review_state(h: &mut Headless, before: &Value) {
    let after = h.app.run("cull.state", json!({})).unwrap();
    for key in ["run", "photo", "counts", "position"] {
        assert_eq!(before[key], after[key], "resizing must preserve saved Review {key}");
    }
}

fn assert_short_header_geometry(h: &Headless, height: f32) {
    let body = h.app.canvas_rect.expect("actual Library canvas");
    let viewport = rect(h, "grid:scroll");
    let title = rect(h, "grid:title");
    let count = rect(h, "grid:count");
    let date = rect(h, "grid:jump-date");
    near(body.top(), 60.0, "quiet title row");
    near(height - viewport.bottom(), 65.0, "unchanged 66pt ribbon, including native rounding");
    assert!(title.bottom() <= count.top(), "collection title overlaps count: {title:?} {count:?}");
    assert!(count.bottom() <= viewport.top() && title.right() <= body.right());
    assert!(date.height() >= 48.0 && date.top() >= viewport.bottom() - 1.0, "real calendar still belongs to the ribbon");
    assert!(rect(h, "slider:thumbSize").top() >= viewport.bottom() - 1.0, "density remains in the ribbon");
    for id in ["grid:scope", "grid:filters", "grid:review-collection"] {
        let r = rect(h, id);
        near(r.height(), 36.0, "unchanged direct target height");
        assert!(!r.intersect(title).is_positive() && !r.intersect(count).is_positive(), "{id} overlaps collection text");
        assert!(r.bottom() <= viewport.top());
    }
}

/// Same saved run, same photos and the actual native headless controls at
/// every 680..700 height. The gallery must not shrink as the window expands.
#[test]
fn compact_library_short_height_has_one_shell_and_continuous_gallery_with_saved_review() {
    let (_fixture, mut h) = gallery("short-library-saved-review", "paper");
    short_saved_review(&mut h);
    let review = h.app.run("cull.state", json!({})).unwrap();
    let library = h.app.run("library.state", json!({})).unwrap();
    let marks = physical_marks(&h);
    let mut previous = None;
    for height in [679.0, 680.0, 681.0, 690.0, 699.0, 700.0, 800.0] {
        h.size = vec2(1024.0, height);
        assert!(h.settle(WAIT));
        let viewport = rect(&h, "grid:scroll");
        if height < 680.0 {
            // Below the new threshold retain the conservative legacy owner.
            assert!(!crate::panels::topbar::library_reference(&h.app, &h.view.ctx));
            assert!(crate::control::widget_hit(&h.app, "icon:filter").is_some_and(|hit| hit.enabled));
            assert!(crate::control::widget_rect(&h.app, "grid:filters").is_none());
        } else {
            assert_short_header_geometry(&h, height);
            assert_compact_shell_controls(&h, h.app.canvas_rect.unwrap(), 1024.0);
            let card = rect(&h, "grid:resume-card");
            let button = rect(&h, "grid:resume");
            near(card.height(), 74.0, "saved Review card size");
            near(button.height(), 36.0, "Resume pointer target");
            assert!(card.contains_rect(button));
            assert!(viewport.height() >= if height == 800.0 { 460.0 } else { 365.0 }, "{height}: {viewport:?}");
            if let Some(last) = previous {
                assert!(viewport.height() + 2.0 >= last, "short resize shrank the gallery at {height}: {viewport:?}");
                if height <= 700.0 {
                    assert!(viewport.height() <= last + 8.0, "short resize should not introduce a height cliff at {height}: {viewport:?}");
                }
            }
            previous = Some(viewport.height());
        }
        assert_saved_review_state(&mut h, &review);
        same_library_state(&library, &h.app.run("library.state", json!({})).unwrap());
        assert_eq!(physical_marks(&h), marks);
    }
    // Real Resume at the reported troublesome height, not a direct command.
    h.size = vec2(1024.0, 681.0);
    assert!(h.settle(WAIT));
    click(&mut h, "grid:resume");
    assert_eq!(h.app.ui.view, ViewMode::Cull);
    assert_saved_review_state(&mut h, &review);
    assert_eq!(physical_marks(&h), marks);
}

#[test]
fn compact_library_short_height_keeps_real_filter_and_scroll_without_a_saved_review() {
    let (_fixture, mut h) = gallery("short-library-no-review", "charcoal");
    h.size = vec2(1024.0, 681.0);
    assert!(h.settle(WAIT));
    assert!(h.app.session.cull_run.is_none());
    assert_short_header_geometry(&h, 681.0);
    assert!(crate::control::widget_rect(&h.app, "grid:resume-card").is_none());
    assert!(crate::control::widget_rect(&h.app, "grid:resume").is_none());
    assert!(rect(&h, "grid:scroll").height() >= 445.0, "no phantom Resume slot");
    let selection = h.app.session.selection.clone();
    let marks = physical_marks(&h);
    command(&mut h, "library.filter", json!({"rating":5}));
    assert!(h.app.session.visible_cloned().is_empty());
    click(&mut h, "grid:scope");
    click(&mut h, "grid:scope-clear");
    assert_eq!(h.app.session.visible_cloned().len(), 12);
    // Keep the independent selected exposure exact; clear-filter may change it.
    command(&mut h, "library.select", json!({"ids":selection.ids,"active":selection.active}));
    let before = h.app.run("library.state", json!({})).unwrap();
    click(&mut h, "grid:jump-date");
    click(&mut h, "grid:jump-date:2026-01");
    same_library_state(&before, &h.app.run("library.state", json!({})).unwrap());
    click(&mut h, "grid:filters");
    assert!(h.app.ui.filter_bar);
    let filter = crate::control::widget_hit(&h.app, "grid:filters").unwrap();
    let access = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    let tree = access.update();
    let node = &tree.nodes.iter().find(|(id, _)| *id == filter.id.accesskit_id()).unwrap().1;
    assert_eq!(node.toggled(), Some(egui::accesskit::Toggled::True));
    click(&mut h, "grid:filters");
    assert!(!h.app.ui.filter_bar);
    click(&mut h, "icon:libraryControls");
    assert!(crate::control::widget_hit(&h.app, "flag:pick").is_some());
    assert!(crate::control::widget_hit(&h.app, "icon:filter").is_some());
    command(&mut h, "view.libraryControls", json!({}));
    assert!(crate::control::widget_hit(&h.app, "grid:filters").is_some());
    assert!(crate::control::widget_rect(&h.app, "flag:pick").is_none());
    ask(&mut h, "ui.set", json!({"thumbSize":320.0}));
    let cursor = rect(&h, "grid:scroll").center();
    ask(&mut h, "ui.move", json!({"x":cursor.x,"y":cursor.y}));
    ask(&mut h, "ui.scroll", json!({"dy":-200.0,"source":"trackpad"}));
    let offset = h.app.grid_scroll.unwrap_or_default();
    assert!(offset > 10.0);
    for height in [690.0, 700.0, 681.0] {
        h.size = vec2(1024.0, height);
        assert!(h.settle(WAIT));
        near(h.app.grid_scroll.unwrap_or_default(), offset, "same scroll anchor");
        same_library_state(&before, &h.app.run("library.state", json!({})).unwrap());
        assert_eq!(physical_marks(&h), marks);
    }
}

#[test]
fn compact_library_short_height_handles_translated_controls_and_dock_fallback() {
    let (_fixture, mut h) = gallery("short-library-translations", "paper");
    h.size = vec2(1024.0, 681.0);
    h.app.integrated_titlebar = true;
    assert!(h.settle(WAIT));
    click(&mut h, "grid:filters");
    assert!(h.app.ui.filter_bar);
    let selection = h.app.session.selection.clone();
    let marks = physical_marks(&h);
    // Predicted body width is 1024 - 256 - 8 = 760; 257 makes it 759.
    for (dock_width, quiet) in [(256.0, true), (257.0, false), (256.0, true)] {
        ask(&mut h, "ui.set", json!({"leftPanel":true,"leftWidth":dock_width}));
        assert_eq!(crate::panels::topbar::library_reference(&h.app, &h.view.ctx), quiet);
        assert!(h.app.ui.filter_bar);
        let (live, retired) = if quiet { ("grid:filters", "icon:filter") } else { ("icon:filter", "grid:filters") };
        let hit = crate::control::widget_hit(&h.app, live).expect("actual direct Filter");
        assert!(hit.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(hit), hit.interact_rect.center()));
        assert!(crate::control::widget_rect(&h.app, retired).is_none());
    }
    for lang in ["de", "fi"] {
        ask(&mut h, "ui.set", json!({"language":lang}));
        assert_translated_title_targets(&h, lang);
        assert!(h.app.ui.filter_bar);
    }
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(physical_marks(&h), marks);
}

#[test]
fn compact_library_short_height_resize_does_not_transfer_a_held_filter_or_resume_press() {
    let (_fixture, mut h) = gallery("short-library-held-press", "paper");
    short_saved_review(&mut h);
    let review = h.app.run("cull.state", json!({})).unwrap();
    let marks = physical_marks(&h);
    let selection = h.app.session.selection.clone();
    for (from, to, pressed) in [(681.0, 700.0, "grid:filters"), (700.0, 681.0, "grid:resume"), (681.0, 679.0, "grid:filters")] {
        h.size = vec2(1024.0, from);
        assert!(h.settle(WAIT));
        let old = rect(&h, pressed).center();
        h.events.push(egui::Event::PointerMoved(old));
        h.step();
        h.events.push(egui::Event::PointerButton { pos: old, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.step();
        h.size = vec2(1024.0, to);
        h.step();
        let new = rect(&h, if to < 680.0 { "icon:filter" } else { "grid:review-collection" }).center();
        h.events.push(egui::Event::PointerMoved(new));
        h.events.push(egui::Event::PointerButton {
            pos: new,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        assert!(h.settle(WAIT));
        assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
        assert!(!h.app.ui.filter_bar);
        assert_eq!(h.app.session.selection, selection);
        assert_eq!(physical_marks(&h), marks);
        assert_saved_review_state(&mut h, &review);
    }
}

#[test]
fn compact_library_short_height_does_not_extend_wide_sidebar_or_narrow_shell_admission() {
    let (_fixture, mut h) = gallery("short-library-admission", "paper");
    let selection = h.app.session.selection.clone();
    let marks = physical_marks(&h);
    for (width, height, quiet) in
        [(1023.0, 681.0, false), (1024.0, 681.0, true), (1239.0, 681.0, true), (1240.0, 681.0, false), (1240.0, 700.0, true)]
    {
        h.size = vec2(width, height);
        assert!(h.settle(WAIT));
        assert_eq!(crate::panels::topbar::library_reference(&h.app, &h.view.ctx), quiet, "{width}×{height}");
        near(h.app.canvas_rect.unwrap().top(), if quiet { 60.0 } else { 98.0 }, "existing owner at viewport boundary");
        assert_eq!(h.app.session.selection, selection);
        assert_eq!(physical_marks(&h), marks);
    }
}
