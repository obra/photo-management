//! Headless tests of the photo grid on a larger synthetic library (issue #35): unchanged frames
//! reuse the view's date runs, layout and stack index and visit only the rows near the screen,
//! while date headers, scrolling to the active photo, keyboard navigation, stacks and
//! crop/orientation changes keep working.

use std::time::Duration;

use lightcraft_catalog::{Op, Photo, PhotoId, Source, Stack, StackId};
use lightcraft_engine::Session;
use serde_json::json;

use crate::headless::Headless;
use crate::state::ViewMode;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);
const SETTLE: Duration = Duration::from_secs(120);
const N: u64 = 3000;

/// `N` photos (missing files: thumbnails fail fast), 40 per capture day, landscape except every
/// fifth; a three-photo stack every 100 photos.
fn library() -> Session {
    let mut s = Session::new();
    for i in 0..N {
        let (w, h) = if i % 5 == 4 { (4000, 6000) } else { (6000, 4000) };
        let path = format!("/lightcraft-grid-test/IMG_{i:05}.jpg");
        let mut p = Photo::new(PhotoId(i + 1), Source::File { path }, &format!("IMG_{i:05}.jpg"), "JPEG", w, h, "2026-01-01T00:00:00");
        let day = i / 40;
        p.captured = Some(format!("2026-{:02}-{:02}T{:02}:00:00", 12 - day / 28, 28 - day % 28, 8 + i % 40 / 4));
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    for k in 0..N / 100 {
        let b = k * 100 + 1;
        let stack = Stack { id: StackId(k + 1), photos: vec![PhotoId(b), PhotoId(b + 1), PhotoId(b + 2)], collapsed: false };
        s.catalog.apply(Op::AddStack { stack }).unwrap();
    }
    s
}

fn grid(view: ViewMode) -> Headless {
    let app = LightcraftApp::new(library(), Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    h.app.ui.view = view;
    h.app.ui.thumb_size = 160.0;
    h.settle(SETTLE);
    h
}

fn widget(h: &Headless, id: &str) -> Option<egui::Rect> {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r)
}

fn select(h: &mut Headless, id: PhotoId) {
    let r = h.request("engine.execute", json!({"command": "library.select", "params": {"ids": [id.0]}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

/// The photo's cell is drawn inside the grid's canvas.
fn on_screen(h: &Headless, id: PhotoId) -> bool {
    let canvas = h.app.canvas_rect.expect("grid drawn");
    widget(h, &format!("thumb:{}", id.0)).is_some_and(|r| canvas.contains_rect(r))
}

/// Unchanged frames build nothing and look only at the cells near the screen.
fn assert_cheap_frames(h: &mut Headless) {
    let before = h.app.caches.grid_stats.clone();
    let frames = 10;
    let passes_before = h.view.ctx.cumulative_pass_nr();
    for _ in 0..frames {
        h.step();
    }
    let s = &h.app.caches.grid_stats;
    let draws = s.frames - before.frames;
    let max_passes = h.view.ctx.options(|o| o.max_passes.get()) as u64;
    assert!((frames..=frames * max_passes).contains(&draws), "{draws} draws across {frames} host frames");
    assert_eq!(draws, h.view.ctx.cumulative_pass_nr() - passes_before, "each emitted UI pass draws the grid");
    assert_eq!(s.view_builds, before.view_builds, "date runs rebuilt on an unchanged frame");
    assert_eq!(s.layout_builds, before.layout_builds, "layout rebuilt on an unchanged frame");
    assert_eq!(s.stack_index_builds, before.stack_index_builds, "stack index rebuilt on an unchanged frame");
    let per_frame = (s.cells_visited - before.cells_visited) / frames;
    assert!(per_frame > 0 && per_frame < 300, "visited {per_frame} of {N} cells per frame");
}

#[test]
fn unchanged_grid_frames_reuse_the_view_and_visit_only_nearby_rows() {
    for view in [ViewMode::PhotoGrid, ViewMode::SquareGrid] {
        let mut h = grid(view);
        assert_eq!(h.app.caches.grid_stats.view_builds, 1, "{view:?}");
        assert_eq!(h.app.caches.grid_stats.stack_index_builds, 1, "{view:?}");
        assert_cheap_frames(&mut h);
        // far down the grid too
        let far = h.app.session.visible()[2500];
        select(&mut h, far);
        assert_cheap_frames(&mut h);
    }
}

#[test]
fn grid_headers_selection_scrolling_stacks_and_shape_changes() {
    let mut h = grid(ViewMode::PhotoGrid);
    let vis = h.app.session.visible().to_vec();
    // the newest day's header heads the grid
    assert!(widget(&h, "group:2026-12-28").is_some(), "{:?}", h.app.widgets.iter().filter(|(w, _)| w.starts_with("group:")).collect::<Vec<_>>());
    assert_eq!(h.app.grid_scroll, Some(0.0));
    // selecting a photo far down scrolls the grid to it; its day's header is drawn (pinned or not)
    let target = PhotoId(2001); // the top of a stack, captured on day 50
    let i = vis.iter().position(|x| *x == target).unwrap();
    select(&mut h, target);
    assert!(h.app.grid_scroll.unwrap() > 1000.0, "{:?}", h.app.grid_scroll);
    assert!(on_screen(&h, target), "the active photo is scrolled into view");
    // stacks: the badge on the stack's top and members
    assert!(widget(&h, &format!("stack:{}", target.0)).is_some(), "stack badge drawn");
    assert!(widget(&h, "stack:2002").is_some(), "stack member badge drawn");
    // keyboard: the next photo becomes active and stays in view
    h.request("ui.key", json!({"key": "right"}), T);
    h.settle(SETTLE);
    let next = vis[i + 1];
    assert_eq!(h.app.session.selection.active, Some(next));
    assert!(on_screen(&h, next));
    // the user's scroll position is kept on unchanged frames
    let y = h.app.grid_scroll;
    assert_cheap_frames(&mut h);
    assert_eq!(h.app.grid_scroll, y);
    // rotating a landscape photo re-lays the grid with its new (portrait) shape
    let landscape = vis[i + 2];
    let before = widget(&h, &format!("thumb:{}", landscape.0)).unwrap();
    assert!(before.width() > before.height(), "{before:?}");
    let layouts = h.app.caches.grid_stats.layout_builds;
    let r = h.request("engine.execute", json!({"command": "photo.rotateRight", "params": {"ids": [landscape.0]}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert!(h.app.caches.grid_stats.layout_builds > layouts, "a shape change re-lays the grid");
    let after = widget(&h, &format!("thumb:{}", landscape.0)).unwrap();
    assert!(after.height() > after.width(), "{after:?}");
    assert_cheap_frames(&mut h);
}

/// Selected photos whose thumbnails have not loaded (or can't) are still marked selected in the
/// justified grid (issue #298), in a light theme too (a white ring vanished on the light grid):
/// the ring of the active photo is heavier than the others' and both are the theme's colours, not
/// fixed white and grey.
#[test]
fn unloaded_thumbnails_show_their_selection() {
    use egui::epaint::Shape;
    let mut h = grid(ViewMode::PhotoGrid);
    h.app.ui.settings.appearance_mode = crate::state::AppearanceMode::Light;
    h.step();
    h.request("engine.execute", json!({"command": "library.selectAll"}), T);
    h.settle(SETTLE);
    let p = crate::theme::ShellPalette::current(&h.view.ctx);
    assert!(crate::theme::current(&h.view.ctx).is_some_and(|k| !k.is_dark()), "light theme");
    let active = h.app.session.selection.active.expect("active");
    let canvas = h.app.canvas_rect.expect("grid drawn");
    let shapes = h.view.painted_shapes();
    // the strokes drawn around a photo's cell in paint order (the widest first): (width, colour)
    let ring = |r: egui::Rect| -> Vec<(f32, egui::Color32)> {
        shapes
            .iter()
            .filter_map(|s| match s {
                Shape::Rect(rs)
                    if rs.stroke.width > 0.0 && rs.stroke_kind == egui::StrokeKind::Outside && (rs.rect.center() - r.center()).length() < 0.5 =>
                {
                    Some((rs.stroke.width, rs.stroke.color))
                }
                _ => None,
            })
            .collect()
    };
    let mut checked = 0;
    let mut saw_active = false;
    // A photo cell is thumb:<numeric id>; its stop and stack badges are separate widgets.
    for (id, r) in h.app.widgets.iter().filter_map(|(w, r)| Some((w.strip_prefix("thumb:")?.parse::<u64>().ok()?, r))) {
        if !canvas.shrink(4.0).contains_rect(*r) {
            continue;
        }
        let strokes = ring(*r);
        if id == active.0 {
            assert_ne!(p.accent, egui::Color32::WHITE, "the light theme's ring must not vanish on its grid");
            assert_eq!(strokes, vec![(2.0, p.accent), (1.0, p.background)], "photo {id}: active ring");
            saw_active = true;
        } else {
            assert_eq!(strokes.iter().map(|(w, _)| *w).sum::<f32>(), 1.5, "photo {id}: selected ring {strokes:?}");
            assert_eq!(strokes.iter().map(|(_, c)| *c).collect::<Vec<_>>(), vec![p.accent], "photo {id}");
        }
        checked += 1;
    }
    assert!(checked >= 3, "checked {checked}");
    assert!(saw_active, "the active photo (top left) was checked");
}

/// A folder of unedited raws on a slow share: the grid must not decode every raw to draw a 512 px
/// thumbnail the embedded camera JPEG already covers. Measured on a 56 MB Fuji RAF over a 1.2 MB/s
/// share, that decode is 45 s a photo, and 149 of them queued in front of the render the user asked
/// for. The embedded JPEG stays a *stand-in* — replaced by a real render — whenever it is not the
/// picture the photo should show.
#[test]
fn an_unedited_raws_thumbnail_skips_the_sensor_decode() {
    use crate::panels::grid::skips_the_real_render;
    // unedited raw, embedded camera JPEG on screen: nothing behind it to render
    assert!(skips_the_real_render(true, true));
    // a cached render of the file was the stand-in, even for an unedited raw: the real one follows
    assert!(!skips_the_real_render(true, false));
    // edited photo, or a raw with no embedded JPEG: render it
    assert!(!skips_the_real_render(false, true));
    assert!(!skips_the_real_render(false, false));
}

/// Press and release the primary button at `at`, one frame apart from the next click (as a real
/// double-click comes in: one click per frame).
fn click_at(h: &mut Headless, at: egui::Pos2) {
    h.events.push(egui::Event::PointerMoved(at));
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.step();
}

/// Double-clicking a stack badge expands or collapses the stack, as in Lightroom (issue #2233): its
/// second click used to undo the first, and the stack stayed as it was. A single click still toggles it.
#[test]
fn double_clicking_a_stack_badge_toggles_the_stack_once() {
    // The Square Grid: a stack's top photo keeps its cell when the stack opens, so the second click of the double
    // click still lands on its badge. In Photo Grid the justified row re-flows around the two photos that join it,
    // and the badge moves out from under the pointer with the width of the window (which is not what this checks).
    let mut h = grid(ViewMode::SquareGrid);
    let top = PhotoId(2001);
    let sid = StackId(21);
    let saved_default = h.app.session.catalog.stack(sid).unwrap().collapsed;
    let collapsed = |h: &Headless| h.app.session.stack_collapsed(sid).unwrap();
    select(&mut h, top);
    let r = h.request("engine.execute", json!({"command": "stack.toggle", "params": {"ids": [top.0]}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert!(collapsed(&h));
    for want in [false, true] {
        let badge = widget(&h, &format!("stack:{}", top.0)).expect("stack badge drawn").center();
        click_at(&mut h, badge);
        // the first click re-lays the grid; the second must still land on this badge, or the test
        // would pass without the fix (a missed second click toggles nothing)
        let moved = widget(&h, &format!("stack:{}", top.0)).expect("stack badge drawn");
        assert!(moved.contains(badge), "the badge moved from under the pointer: {moved:?}");
        click_at(&mut h, badge);
        h.settle(SETTLE);
        assert_eq!(collapsed(&h), want, "a double-click toggles the stack once");
        assert_eq!(h.app.ui.view, ViewMode::SquareGrid, "a double-click on the badge doesn't open the photo");
        // the next double-click is apart from this one
        for _ in 0..60 {
            h.step();
        }
    }
    let badge = widget(&h, &format!("stack:{}", top.0)).unwrap().center();
    click_at(&mut h, badge);
    h.settle(SETTLE);
    assert!(!collapsed(&h), "a single click toggles it");
    assert_eq!(h.app.session.catalog.stack(sid).unwrap().collapsed, saved_default, "saved stack default unchanged");
}

#[test]
fn grid_stack_badge_toggles_a_stack_that_is_not_selected() {
    let mut h = grid(ViewMode::PhotoGrid);
    // a stack on screen, and a loose photo as the active one
    let top = PhotoId(2001);
    select(&mut h, top);
    let vis = h.app.session.visible().to_vec();
    let i = vis.iter().position(|p| *p == top).unwrap();
    let loose = vis[i.saturating_sub(1)..].iter().copied().find(|p| h.app.session.catalog.stack_of(*p).is_none()).unwrap();
    select(&mut h, loose);
    assert!(!h.app.session.selection.contains(top));
    assert!(widget(&h, &format!("stack:{}", top.0)).is_some(), "badge drawn");
    let r = h.request("ui.clickWidget", json!({"id": format!("stack:{}", top.0)}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert_eq!(
        h.app.session.stack_collapsed(h.app.session.catalog.stack_of(top).unwrap().id),
        Some(true),
        "a click on an unselected stack's badge toggles it"
    );
    assert!(!h.app.session.catalog.stack_of(top).unwrap().collapsed, "saved stack default remains open");
    assert_eq!((h.app.session.selection.ids.to_vec(), h.app.session.selection.active), (vec![loose], Some(loose)), "and leaves the selection alone");
}

/// What the grid shows (its date runs, and each cell's shape) is what a grid made afresh for the
/// same list shows.
fn assert_as_made_afresh(h: &mut Headless, what: &str) {
    let vis = h.app.session.visible().to_vec();
    if vis.is_empty() {
        // (no photo matches: the grid says so and draws none)
        return;
    }
    let (runs, shapes) = h.app.caches.grid.runs_and_shapes().expect("the grid was drawn");
    let cat = &h.app.session.catalog;
    let by = crate::panels::grid::resolve_group(h.app.session.sort.group, h.app.ui.thumb_size);
    assert_eq!(*runs, cat.date_runs(&vis, h.app.session.sort.key, by), "date runs {what}");
    // (the square grid's cells are all alike: it reads no shape)
    let fresh: Vec<f32> =
        if h.app.ui.view == ViewMode::SquareGrid { Vec::new() } else { vis.iter().map(|id| crate::panels::grid::shape_of(cat, *id)).collect() };
    assert_eq!(shapes, fresh, "cell shapes {what}");
}

fn photo(h: &mut Headless, n: u64, captured: &str) -> Op {
    let id = h.app.session.catalog.alloc_photo_id();
    let (w, h_) = if n.is_multiple_of(3) { (4000, 6000) } else { (6000, 4000) };
    let mut p = Photo::new(
        id,
        Source::File { path: format!("/lightcraft-grid-test/NEW_{n:05}.jpg") },
        &format!("NEW_{n:05}.jpg"),
        "JPEG",
        w,
        h_,
        "2026-01-02T00:00:00",
    );
    p.captured = Some(captured.to_string());
    Op::AddPhoto { photo: Box::new(p) }
}

/// An import lands its photos a batch at a time: the grid reads the batch's photos, not the
/// whole list again (at 180,000 photos that was most of a 100 ms frame per batch). An edit to a
/// photo's date or shape reads that photo.
#[test]
fn a_batch_of_new_photos_or_an_edit_to_one_is_read_photo_by_photo() {
    let mut h = grid(ViewMode::PhotoGrid);
    let read = h.app.caches.grid_stats.photos_read;
    assert_eq!(read, N, "the first frame reads every photo");
    // sixteen photos, on days already shown, a new day, and with no date at all
    let ops: Vec<Op> = (0..16)
        .map(|k| {
            let day = ["2026-12-28T09:30:00", "2026-11-03T10:00:00", "2027-01-05T12:00:00", "nope"][k as usize % 4];
            photo(&mut h, k, day)
        })
        .collect();
    h.app.session.commit("Import", Op::Batch { ops }).unwrap();
    h.step();
    assert_eq!(h.app.caches.grid_stats.photos_read - read, 16, "only the batch's photos are read");
    assert!(widget(&h, "group:2027-01-05").is_some(), "the new day heads the grid");
    assert_as_made_afresh(&mut h, "after the batch");
    // a photo taken on another day: it moves there, and only it is read
    let read = h.app.caches.grid_stats.photos_read;
    h.app.session.commit("Capture time", Op::SetCaptured { id: PhotoId(500), captured: Some("2027-02-01T08:00:00".into()) }).unwrap();
    h.step();
    assert_eq!(h.app.caches.grid_stats.photos_read - read, 1, "only the photo edited is read");
    assert!(widget(&h, "group:2027-02-01").is_some(), "its new day heads the grid");
    assert_as_made_afresh(&mut h, "after a capture time");
}

/// Switching between Automatic and Day regroups the same photos: the runs are rebuilt from the
/// groups already read, not from the photos again.
#[test]
fn switching_between_automatic_and_day_grouping_reads_no_photo_again() {
    use lightcraft_catalog::dates::GroupBy;
    let mut h = grid(ViewMode::PhotoGrid);
    h.app.session.sort.group = GroupBy::Auto;
    h.step();
    for (to, what) in [(GroupBy::Day, "to Day"), (GroupBy::Auto, "back to Automatic")] {
        let (read, builds) = (h.app.caches.grid_stats.photos_read, h.app.caches.grid_stats.view_builds);
        h.app.session.sort.group = to;
        h.step();
        assert!(h.app.caches.grid_stats.view_builds > builds, "the runs were rebuilt {what}");
        assert_eq!(h.app.caches.grid_stats.photos_read, read, "no photo is read again {what}");
        assert_as_made_afresh(&mut h, what);
    }
}

/// Whatever the edit, the grid shows what a grid made afresh would: followed photo by photo when
/// the list changed by the photos the edit touched, else read whole.
#[test]
fn a_grid_followed_through_edits_shows_what_a_grid_made_afresh_shows() {
    for seed in [11u64, 12, 13, 14, 15] {
        let mut h = grid(ViewMode::PhotoGrid);
        let mut dice = seed;
        let mut roll = |sides: u64| {
            dice = lightcraft_catalog::mix64(dice);
            dice % sides
        };
        for step in 0..120 {
            let vis = h.app.session.visible().to_vec();
            if vis.is_empty() {
                // (no picks shown: back to every photo)
                h.app.session.filter.flag = None;
                continue;
            }
            let id = vis[roll(vis.len() as u64) as usize].0;
            let n = roll(1000);
            match roll(12) {
                0 => {
                    let ops: Vec<Op> = (0..1 + roll(20))
                        .map(|k| photo(&mut h, n * 100 + k, &format!("2026-{:02}-{:02}T10:00:00", 1 + n % 12, 1 + k % 28)))
                        .collect();
                    h.app.session.commit("Import", Op::Batch { ops }).unwrap();
                }
                1 => {
                    let _ = h.app.session.commit("Delete", Op::SetDeleted { id: PhotoId(id), deleted: true });
                }
                2 => {
                    let _ = h
                        .app
                        .session
                        .commit("Capture time", Op::SetCaptured { id: PhotoId(id), captured: Some(format!("2026-{:02}-03T10:00:00", 1 + n % 12)) });
                }
                3 => {
                    h.app.session.execute("library.select", &json!({"ids": [id]})).unwrap();
                    let r = h.app.session.execute("photo.rotateRight", &json!({}));
                    assert!(r.is_ok(), "{r:?}");
                }
                4 => {
                    let mut d = (*h.app.session.catalog.photo(PhotoId(id)).unwrap().develop).clone();
                    d.crop.geometry.rect = lightcraft_geom::Rect::new(0.1, 0.0, 0.9 - 0.1 * (n % 4) as f64, 1.0);
                    h.app
                        .session
                        .commit("Crop", Op::SetDevelop { id: PhotoId(id), settings: std::sync::Arc::new(d), label: "Crop".into(), edited: None })
                        .unwrap();
                }
                5 => h.app.session.commit("Rating", Op::SetRating { id: PhotoId(id), rating: (n % 6) as u8 }).unwrap(),
                6 => {
                    let key = ["captureDate", "fileName", "importDate"][n as usize % 3];
                    let r = h.app.session.execute("library.sort", &json!({"key": key, "ascending": n.is_multiple_of(2)}));
                    assert!(r.is_ok(), "{r:?}");
                }
                7 => {
                    // a stack: an edit to more than its photos, read whole
                    let other = vis[n as usize % vis.len()].0;
                    let _ = h.app.session.execute("stack.group", &json!({"ids": [id, other], "top": id, "collapsed": n.is_multiple_of(2)}));
                }
                8 => {
                    let _ = h.app.session.execute("edit.undo", &json!({}));
                }
                9 => {
                    // picks, for the filter below to show some
                    for k in 0..1 + n % 40 {
                        let p = vis[(n as usize * 7 + k as usize * 13) % vis.len()];
                        h.app.session.commit("Flag", Op::SetFlag { id: p, flag: lightcraft_catalog::Flag::Pick }).unwrap();
                    }
                }
                10 => h.app.ui.view = if h.app.ui.view == ViewMode::PhotoGrid { ViewMode::SquareGrid } else { ViewMode::PhotoGrid },
                _ => h.app.session.filter.flag = n.is_multiple_of(2).then_some(lightcraft_catalog::Flag::Pick),
            }
            h.step();
            assert_as_made_afresh(&mut h, &format!("seed {seed}, after step {step}"));
        }
    }
}

/// The empty view names Import Photos' key as the menu bar writes it, as it is bound, not a
/// fixed English "Cmd+Shift+I" on every platform.
#[test]
fn the_empty_view_names_the_import_shortcut_of_this_platform() {
    use crate::menubar::shortcut_text;
    use crate::panels::grid::import_way_in;
    let mut keymap = crate::state::AppSettings::default().keymap;
    for mac in [true, false] {
        let (way, key) = import_way_in(&keymap, mac);
        assert_eq!(key, Some(shortcut_text("Cmd+Shift+I", mac)));
        assert!(!way.contains("Cmd+Shift+I"), "{way}");
    }
    assert_eq!(import_way_in(&keymap, false).1.as_deref(), Some("Ctrl+Shift+I"));
    // a remapped key is the one shown
    crate::shortcuts::assign(&mut keymap, "file.addPhotos", Some("Cmd+Alt+I")).unwrap();
    for mac in [true, false] {
        assert_eq!(import_way_in(&keymap, mac).1, Some(shortcut_text("Cmd+Alt+I", mac)));
    }
    // and none at all names no key
    crate::shortcuts::assign(&mut keymap, "file.addPhotos", None).unwrap();
    assert_eq!(import_way_in(&keymap, true).1, None);
}

/// A narrow grid wraps the empty view's way in (a long translation with its shortcut would run
/// out of the window on one line) and keeps the shortcut visible.
#[test]
fn the_empty_views_way_in_wraps_in_a_narrow_grid_and_keeps_its_shortcut() {
    let mut h = Headless::new(LightcraftApp::new(Session::with_demo(), Services::default()), [420.0, 700.0], 1.0);
    let album = h.app.session.execute("album.create", &json!({"name": "Empty"})).unwrap()["id"].as_u64().unwrap();
    h.app.session.execute("library.source", &json!({"kind": "album", "id": album})).unwrap();
    h.app.ui.view = ViewMode::PhotoGrid;
    assert_eq!(h.request("ui.set", json!({"language": "de"}), T)["ok"], true);
    h.step();
    h.step();
    let texts: Vec<_> = h
        .view
        .painted_shapes()
        .iter()
        .filter_map(|s| match s {
            egui::Shape::Text(t) => Some(t.galley.clone()),
            _ => None,
        })
        .collect();
    crate::i18n::set_language(crate::i18n::Locale::En);
    let way = crate::i18n::Locale::De.tr("Import photos with File → Import Photos…, or drop them here");
    let g = texts.iter().find(|g| g.job.text == way).unwrap_or_else(|| panic!("the way in is painted: {:?}", h.painted_text()));
    assert!(g.rows.len() > 1, "wrapped on a narrow grid: {} row(s) of {:?}", g.rows.len(), g.size());
    assert!(g.size().x < 420.0, "inside the window: {:?}", g.size());
    let key = crate::menubar::shortcut_text("Cmd+Shift+I", cfg!(target_os = "macos"));
    assert!(h.painted_text().iter().any(|t| t.contains(&key)), "the shortcut stays visible: {:?}", h.painted_text());
}

// The Review round trip is about the contact sheet the photographer was
// actually looking at, not the active photo or the last cached scroll number.
fn review_library_context(h: &mut Headless) -> serde_json::Value {
    let visible = h.app.session.visible_cloned();
    json!({
        "library": h.app.session.library_generation(),
        "source": h.app.session.source,
        "folder": h.app.session.library_folder,
        "filter": h.app.session.filter,
        "browse": h.app.session.browse,
        "narrow": h.app.session.narrow(),
        "sort": h.app.session.sort,
        "selection": h.app.session.selection,
        "visible": visible,
    })
}

fn assert_review_context(h: &mut Headless, expected: &serde_json::Value) {
    let actual = review_library_context(h);
    for (key, value) in expected.as_object().unwrap() {
        assert!(actual.get(key) == Some(value), "Review changed Library context field {key}");
    }
}

fn physical_marks(h: &Headless) -> Vec<(PhotoId, lightcraft_catalog::Flag, u8, Option<lightcraft_catalog::ColorLabel>)> {
    let mut marks: Vec<_> = h.app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label)).collect();
    marks.sort_by_key(|m| m.0);
    marks
}

fn review_input(h: &mut Headless, method: &str, params: serde_json::Value) {
    let r = h.request(method, params, T);
    assert_eq!(r["ok"], true, "{method}: {r}");
    assert!(h.settle(SETTLE), "{method} did not settle");
}

fn viewport_card(h: &Headless, id: PhotoId) -> Option<egui::Rect> {
    let viewport = widget(h, "grid:scroll")?;
    let name = format!("thumb:{}", id.0);
    let rect = widget(h, &name)?;
    // Ordinary grid registers a screen each side for prefetch. Registration
    // alone cannot prove the card was in view. Require its real painted hit.
    (viewport.contains_rect(rect) && crate::control::widget_target_visible(&h.view.ctx, crate::control::widget_hit(&h.app, &name), rect.center()))
        .then_some(rect)
}

fn visible_contact_anchor(h: &Headless, order: &[PhotoId]) -> (PhotoId, f32) {
    let viewport = widget(h, "grid:scroll").expect("painted contact-sheet viewport");
    order
        .iter()
        .filter_map(|&id| viewport_card(h, id).map(|r| (id, r)))
        .min_by(|(_, a), (_, b)| a.top().total_cmp(&b.top()).then(a.left().total_cmp(&b.left())))
        .map(|(id, r)| (id, r.top() - viewport.top()))
        .expect("a fully visible, genuinely hittable card")
}

fn review_grid_with_mixed_pair(view: ViewMode) -> Headless {
    use lightcraft_catalog::{ColorLabel, Flag, MediaKind};
    let mut s = library();
    let jpg = PhotoId(1);
    let raw = PhotoId(N + 1);
    let mut sibling = Photo::new(
        raw,
        Source::File { path: "/lightcraft-grid-test/IMG_00000.NEF".into() },
        "IMG_00000.NEF",
        "NEF",
        6000,
        4000,
        "2026-01-01T00:00:00",
    );
    sibling.kind = MediaKind::Raw;
    sibling.captured = s.catalog.photo(jpg).unwrap().captured.clone();
    s.catalog.apply(Op::AddPhoto { photo: Box::new(sibling) }).unwrap();
    for (id, flag) in [(jpg, Flag::Pick), (raw, Flag::Reject)] {
        s.catalog.apply(Op::SetFlag { id, flag }).unwrap();
    }
    s.catalog.apply(Op::SetRating { id: PhotoId(3), rating: 3 }).unwrap();
    s.catalog.apply(Op::SetLabel { id: PhotoId(3), label: Some(ColorLabel::Blue) }).unwrap();
    assert!(!s.catalog.settings().pairs, "physical gestures remain independent");
    assert_eq!(s.catalog.shown_for(jpg), raw, "RAW/JPEG are one visual exposure");
    assert_eq!(s.catalog.companions(raw), &[jpg]);
    assert_eq!(s.catalog.photos().count(), N as usize + 1);
    let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
    app.ui.settings.gpu = false;
    app.ui.thumb_size = 160.0;
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    let command = if view == ViewMode::SquareGrid { "view.squareGrid" } else { "view.photoGrid" };
    review_input(&mut h, "engine.execute", json!({"command": command}));
    assert_eq!(h.app.ui.view, view);
    h
}

#[test]
fn review_return_restores_the_ordinary_contact_sheet_not_the_offscreen_selection() {
    for (view, leave_by_escape) in [(ViewMode::PhotoGrid, false), (ViewMode::SquareGrid, true)] {
        // 3000 exposure leads plus one physical companion: always below the
        // 4096 virtual-grid boundary, and no costly source image decoding.
        let mut h = review_grid_with_mixed_pair(view);
        let order = h.app.session.visible_cloned();
        assert_eq!(order.len(), N as usize);
        let selected = order[1500];
        select(&mut h, selected);
        assert!(viewport_card(&h, selected).is_some(), "active starts on screen");
        let viewport = widget(&h, "grid:scroll").unwrap();
        let at = viewport.center();
        review_input(&mut h, "ui.move", json!({"x":at.x,"y":at.y}));
        review_input(&mut h, "ui.scroll", json!({"dy":-1100.0,"source":"trackpad"}));
        assert!(viewport_card(&h, selected).is_none(), "the photographer left the selection offscreen");
        let old_selected = format!("thumb:{}", selected.0);
        let viewport = widget(&h, "grid:scroll").unwrap();
        assert!(widget(&h, &old_selected).is_none_or(|r| !r.intersect(viewport).is_positive()), "not merely a partially visible selection");
        let (anchor, old_y) = visible_contact_anchor(&h, &order);
        assert_ne!(anchor, selected);
        let context = review_library_context(&mut h);
        let marks = physical_marks(&h);

        review_input(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
        assert_eq!(h.app.ui.view, ViewMode::Cull);
        assert_ne!(h.app.session.cull_run.as_ref().unwrap().staged(), Some(selected.0), "offscreen active is not a deliberate visible entry");
        assert_review_context(&mut h, &context);
        assert!(physical_marks(&h) == marks, "Review changed exact physical marks");
        if leave_by_escape {
            review_input(&mut h, "ui.key", json!({"key":"Escape"}));
        } else {
            review_input(&mut h, "ui.clickWidget", json!({"id":"lens:grid"}));
        }
        assert_eq!(h.app.ui.view, view);
        assert_review_context(&mut h, &context);
        assert!(physical_marks(&h) == marks, "Review changed exact physical marks");
        let viewport = widget(&h, "grid:scroll").unwrap();
        let rect = viewport_card(&h, anchor).expect("same contact-sheet card must still be actually visible");
        let new_y = rect.top() - viewport.top();
        assert!((new_y - old_y).abs() <= 1.0, "{view:?}: anchor {anchor:?} moved {old_y} -> {new_y}");
        assert!(
            widget(&h, &old_selected).is_none_or(|r| !r.intersect(viewport).is_positive()),
            "return must not follow the offscreen active selection"
        );
    }
}

#[test]
fn first_review_from_a_painted_selection_stages_it_and_compatible_resume_keeps_the_run_cursor() {
    let mut app = LightcraftApp::new(Session::with_demo(), Services { png: None, ..Default::default() });
    app.ui.settings.gpu = false;
    let mut h = Headless::new(app, [1440.0, 800.0], 1.0);
    review_input(&mut h, "ui.set", json!({"view":"photoGrid","thumbSize":420.0,"leftPanel":false,"right":"none"}));
    let chosen = PhotoId(3);
    select(&mut h, chosen);
    assert!(viewport_card(&h, chosen).is_some(), "selected entry is a fully painted, hittable card");
    // Explicit pointer selection: not an inferred active ID from another view.
    review_input(&mut h, "ui.clickWidget", json!({"id":"thumb:3"}));
    assert_eq!(h.app.session.active(), Some(chosen));
    assert_eq!(h.app.session.selection.ids.as_slice(), &[chosen]);
    assert!(h.app.session.cull_run.is_none(), "this is the first source-only Review");
    let context = review_library_context(&mut h);
    let marks = physical_marks(&h);
    let mut expected: Vec<_> = h.app.session.cull_source_ids().iter().map(|&id| h.app.session.catalog.shown_for(id).0).collect();
    expected.sort_unstable();
    expected.dedup();
    assert_eq!(expected.len(), 24, "the whole source, not just the selected photo");
    review_input(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
    assert_eq!(h.app.ui.view, ViewMode::Cull);
    let run = h.app.session.cull_run.as_ref().expect("Review started");
    let serial = run.serial;
    let source = run.source_key().to_owned();
    assert!(run.run().observed_only(), "Review is an observed run");
    assert!(run.run().shows(chosen.0), "selected card is a shown member");
    let frozen_scope = run.run().scope();
    let partition: Vec<_> = (0..run.run().stops().len()).map(|i| run.run().stops().frames(i).to_vec()).collect();
    let mut actual = run.run().stops().all().to_vec();
    actual.sort_unstable();
    assert_eq!(actual, expected, "selected-entry must not narrow the frozen run");
    assert_eq!(run.staged(), Some(chosen.0), "new Review starts at the genuinely visible selected card");
    assert_review_context(&mut h, &context);

    // Move Review only, without changing the Library selection. Re-entering
    // a compatible existing run must NOT jump back to that selected card.
    review_input(&mut h, "engine.execute", json!({"command":"cull.go","params":{"photo":1,"run":serial,"libraryGeneration":context["library"]}}));
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().staged(), Some(1));
    review_input(&mut h, "ui.clickWidget", json!({"id":"lens:grid"}));
    review_input(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
    let resumed = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!((resumed.serial, resumed.staged(), resumed.source_key()), (serial, Some(1), source.as_str()));
    assert_eq!(resumed.run().scope(), frozen_scope);
    assert!(resumed.run().observed_only());
    let resumed_partition: Vec<_> = (0..resumed.run().stops().len()).map(|i| resumed.run().stops().frames(i).to_vec()).collect();
    assert_eq!(resumed_partition, partition);
    let mut actual = resumed.run().stops().all().to_vec();
    actual.sort_unstable();
    assert_eq!(actual, expected);
    assert_review_context(&mut h, &context);
    assert!(physical_marks(&h) == marks, "Review changed exact physical marks");
}

/// A compact ordinary grid of landscape records, a named source and filter. The files are
/// intentionally absent; layout/interaction must not depend on source-image decoding.
fn thumbnail_reflow_grid() -> Headless {
    use lightcraft_catalog::Flag;
    let mut s = Session::new();
    let ids: Vec<u64> = (1..=30).collect();
    for &n in &ids {
        let name = format!("Frame-{n:02}.jpg");
        let path = format!("/lightcraft-grid-size-test/{name}");
        let p = Photo::new(PhotoId(n), Source::File { path }, &name, "JPEG", 960, 640, "2026-01-01T00:00:00");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        s.catalog.apply(Op::SetRating { id: PhotoId(n), rating: if [11, 15, 18, 23, 26].contains(&n) { 0 } else { 1 } }).unwrap();
    }
    s.catalog.apply(Op::SetFlag { id: PhotoId(5), flag: Flag::Pick }).unwrap();
    s.catalog.apply(Op::SetFlag { id: PhotoId(7), flag: Flag::Reject }).unwrap();
    let album = s.execute("album.create", &json!({"name":"Geometry contact sheet","ids":ids})).unwrap()["id"].as_u64().unwrap();
    let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
    app.ui.settings.gpu = false;
    app.ui.thumb_size = 220.0;
    let mut h = Headless::new(app, [1025.0, 800.0], 1.0);
    review_input(&mut h, "engine.execute", json!({"command":"view.theme","params":{"theme":"paper"}}));
    review_input(&mut h, "engine.execute", json!({"command":"view.photoGrid"}));
    review_input(&mut h, "engine.execute", json!({"command":"library.source","params":{"kind":"album","id":album,"wait":true}}));
    review_input(&mut h, "engine.execute", json!({"command":"library.sort","params":{"key":"fileName","ascending":true,"group":"none"}}));
    review_input(&mut h, "engine.execute", json!({"command":"library.filter","params":{"rating":1,"wait":true}}));
    let active = PhotoId(25);
    assert_eq!(h.app.session.visible_cloned().len(), 25);
    assert!(h.app.session.visible_cloned().contains(&active));
    select(&mut h, active);
    // Missing-file thumbnails can finish before the ordinary selection's egui
    // scroll glide. Headless::settle only waits for 12 quiet frames (0.2s),
    // not the full scroll animation. Advance the actual simulated clock by
    // its configured bound, like the date-jump fixture; no offset injection
    // or reduced-motion setting. The real card must still be fully hittable.
    let glide = f64::from(h.view.ctx.global_style().scroll_animation.duration.max);
    let deadline = h.time() + glide;
    assert!(h.step_until(SETTLE, |h| h.time() > deadline), "bounded initial active-follow glide");
    assert!(h.settle(SETTLE), "settling after the initial active-follow glide");
    assert_eq!(h.app.session.selection.active, Some(active));
    assert_eq!(h.app.session.selection.ids.as_slice(), &[active]);
    assert!(viewport_card(&h, active).is_some(), "selected late card starts genuinely visible");
    h
}

#[test]
fn increasing_thumbnails_keeps_the_visible_active_card_in_the_ordinary_compact_grid() {
    let mut h = thumbnail_reflow_grid();
    let active = PhotoId(25);
    let context = review_library_context(&mut h);
    let marks = physical_marks(&h);
    // Real View command from the packaged failing replay: from three
    // columns to two, not a diagnostic pixel scroll or selection command.
    for _ in 0..5 {
        review_input(&mut h, "engine.execute", json!({"command":"view.thumbSizeUp"}));
        assert!(viewport_card(&h, active).is_some(), "the selected camera exposure vanished at {}", h.app.ui.thumb_size);
        assert_review_context(&mut h, &context);
        assert_eq!(physical_marks(&h), marks);
    }
    // Decreasing size preserves the same selected target too.
    review_input(&mut h, "engine.execute", json!({"command":"view.thumbSizeDown"}));
    assert!(viewport_card(&h, active).is_some());
    assert_review_context(&mut h, &context);
    assert_eq!(physical_marks(&h), marks);
}

#[test]
fn thumbnail_size_change_never_overrides_a_deliberately_scrolled_away_selection() {
    let mut h = thumbnail_reflow_grid();
    let active = PhotoId(25);
    let context = review_library_context(&mut h);
    let marks = physical_marks(&h);
    let at = widget(&h, "grid:scroll").unwrap().center();
    review_input(&mut h, "ui.move", json!({"x":at.x,"y":at.y}));
    // A fresh viewport gesture arriving with a size command wins this frame.
    h.app.run("view.thumbSizeUp", json!({})).unwrap();
    h.events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 10000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    assert!(h.settle(SETTLE));
    assert!(h.app.grid_scroll.unwrap() < 1.0);
    assert!(viewport_card(&h, active).is_none());
    let viewport = widget(&h, "grid:scroll").unwrap();
    assert!(widget(&h, "thumb:25").is_none_or(|r| !r.intersect(viewport).is_positive()), "active really is offscreen");

    // A subsequent size command while the selection is offscreen must not
    // jump to it. The top of this scroll excursion stays visible.
    review_input(&mut h, "engine.execute", json!({"command":"view.thumbSizeUp"}));
    assert!(h.app.grid_scroll.unwrap() < 1.0);
    assert!(viewport_card(&h, active).is_none());
    let viewport = widget(&h, "grid:scroll").unwrap();
    assert!(widget(&h, "thumb:25").is_none_or(|r| !r.intersect(viewport).is_positive()), "reflow did not reveal even part of active");
    assert!(viewport_card(&h, PhotoId(1)).is_some());
    assert_review_context(&mut h, &context);
    assert_eq!(physical_marks(&h), marks);
}

// Authored compact contact sheet with multiple real collapsed groups. The
// first post-key geometry sample must show the current logical card, not an
// offscreen new selection while the previous animated glide catches up.
#[test]
fn keyboard_active_follow_reveals_collapsed_cards_without_disabling_other_motion() {
    use lightcraft_catalog::Flag;
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("keyboard-active-follow-snap", 26, [640, 480]);
    let app = lib.app();
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    let mut physical: Vec<_> = h.app.session.catalog.photos().map(|p| p.id).collect();
    physical.sort_unstable();
    for ids in physical[..20].as_chunks::<2>().0 {
        h.app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":true})).unwrap();
    }
    h.app.run("photo.flag", json!({"id":physical[1],"flag":"pick"})).unwrap();
    h.app.run("photo.rate", json!({"id":physical[2],"rating":3})).unwrap();
    h.app.run("photo.flag", json!({"id":physical[3],"flag":"reject"})).unwrap();
    assert_eq!(h.app.session.catalog.photo(physical[1]).unwrap().flag, Flag::Pick);
    h.app.run("view.reduceMotion", json!({"on":false})).unwrap();
    h.app.run("view.theme", json!({"theme":"paper"})).unwrap();
    h.app.run("view.photoGrid", json!({})).unwrap();
    h.app.run("library.sort", json!({"key":"fileName","ascending":true,"group":"none"})).unwrap();
    h.app.ui.thumb_size = 330.0;
    let visible = h.app.session.visible_cloned();
    assert_eq!(visible.len(), 16);
    assert_eq!(visible[0], physical[0]);
    h.app.run("library.select", json!({"ids":[visible[0]],"active":visible[0]})).unwrap();
    assert!(h.settle(SETTLE));
    let marks = physical_marks(&h);
    assert!(viewport_card(&h, visible[0]).is_some());
    // No settle between navigation keys. ui.widgets is the same actual
    // first available geometry observation as the packaged paired gate.
    for &expected in visible.iter().skip(1) {
        assert_eq!(h.request("ui.key", json!({"key":"Right"}), T)["ok"], true);
        assert_eq!(h.request("ui.inspect", json!({}), T)["ok"], true);
        assert_eq!(h.request("ui.widgets", json!({"filter":"thumb:"}), T)["ok"], true);
        assert_eq!(h.app.session.selection.active, Some(expected));
        assert_eq!(h.app.session.selection.ids.as_slice(), &[expected]);
        let viewport = widget(&h, "grid:scroll").expect("real grid viewport");
        let card = widget(&h, &format!("thumb:{}", expected.0)).expect("actual selected card");
        assert!(viewport.expand(1.0).contains_rect(card), "active {expected:?} is clipped during fast browsing: {card:?} in {viewport:?}");
        assert!(crate::control::widget_target_visible(
            &h.view.ctx,
            crate::control::widget_hit(&h.app, &format!("thumb:{}", expected.0)),
            card.center()
        ));
    }
    assert_eq!(physical_marks(&h), marks);
    // Explicit manual scrolling must still own the viewport. The previous
    // one-shot keyboard reveal must not follow the selection again.
    assert!(h.settle(SETTLE));
    let bottom = h.app.grid_scroll.unwrap();
    let center = widget(&h, "grid:scroll").unwrap().center();
    review_input(&mut h, "ui.move", json!({"x":center.x,"y":center.y}));
    review_input(&mut h, "ui.scroll", json!({"dy":2000.0,"source":"trackpad"}));
    assert!(h.app.grid_scroll.unwrap() < bottom - 100.0);
    let manual = h.app.grid_scroll;
    for _ in 0..8 {
        h.step();
    }
    assert_eq!(h.app.grid_scroll, manual);
    assert_eq!(h.app.session.selection.active, visible.last().copied());
    assert!(viewport_card(&h, *visible.last().unwrap()).is_none());
    assert_eq!(physical_marks(&h), marks);
    // The global animation setting is not modified. An independent
    // command-driven selection remains the ordinary glide path.
    assert!(!h.app.reduce_motion());
    assert!(h.view.ctx.global_style().scroll_animation.duration.max > 0.0);
    h.app.run("library.select", json!({"ids":[visible[0]],"active":visible[0]})).unwrap();
    assert!(h.settle(SETTLE));
    let near = h.app.grid_scroll.unwrap();
    h.app.run("library.select", json!({"ids":[visible[visible.len()-2]],"active":visible[visible.len()-2]})).unwrap();
    h.step();
    assert!(h.app.grid_scroll.unwrap() <= near + 100.0, "an ordinary source command should not borrow the keyboard snap");
    assert_eq!(physical_marks(&h), marks);
}
