use crate::tests::fixtures::SyntheticLibrary;
use crate::{LightcraftApp, Services, headless::Headless};
use serde_json::json;
use std::time::Duration;

#[test]
fn add_in_place_menu_routes_real_folder_import_without_copy_review() {
    let files = SyntheticLibrary::with_photos("shell-in-place", 3);
    let folder = files.paths()[0].parent().unwrap().to_str().unwrap().to_string();
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::new().with_fs(), Services::default()), [1100.0, 700.0], 1.0);
    h.app.run("file.addInPlaceFolder", json!({"path":folder})).unwrap();
    assert!(h.app.import_shell.open);
    assert!(h.app.scan.is_none(), "archive ingest is not the card-copy review");
    assert!(h.step_until(Duration::from_secs(30), |h| h.app.session.catalog.len() == 3));
    h.step();
    let state = h.app.session.execute("ingest.state", &json!({})).unwrap();
    assert_eq!(state["last"]["added"], 3);
    assert_eq!(state["last"]["found"], 3);
}

#[test]
fn import_activity_controls_are_real_and_cancel_leaves_arrivals() {
    let files = SyntheticLibrary::with_photos("shell-ingest-controls", 8);
    let more = SyntheticLibrary::with_dimensions("shell-ingest-controls-more", 8, [65, 49]);
    let folder = files.paths()[0].parent().unwrap().to_str().unwrap().to_string();
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::new().with_fs(), Services::default()), [1100.0, 700.0], 1.0);
    let deadline = Duration::from_secs(30);
    let enabled =
        |h: &Headless, wanted: &str| h.app.widget_hits.iter().any(|(id, hit)| id == wanted && hit.enabled && hit.interact_rect.is_positive());
    h.app.run("file.addInPlaceFolder", json!({"path":folder})).unwrap();
    h.app.run("ingest.pause", json!({})).unwrap();
    assert_eq!(h.app.import_shell.state["status"], "paused", "authoritative snapshot updated immediately");

    // The real worker may have finished its reads before the new egui window
    // has settled. Hold the *poll cadence* until the click, so the state being
    // tested is a real paused engine run, not a fabricated paused snapshot.
    // Each actual control command restores the normal cadence.
    h.app.caches.ingest_next_pump = f64::MAX;
    assert!(h.step_until(deadline, |h| enabled(h, "importShell:resume") && enabled(h, "importShell:cancel")));
    assert_eq!(h.app.session.execute("ingest.state", &json!({})).unwrap()["status"], "paused");
    let result = h.request("ui.clickWidget", json!({"id":"importShell:resume"}), deadline);
    assert_eq!(result["ok"], true, "{result}");
    assert_ne!(h.app.session.execute("ingest.state", &json!({})).unwrap()["status"], "paused", "actual Resume widget changed engine state");
    assert!(h.step_until(deadline, |h| h.app.import_shell.state["last"]["status"] == "finished" && h.app.session.catalog.len() == 8));

    let folder = more.paths()[0].parent().unwrap().to_str().unwrap().to_string();
    h.app.run("file.addInPlaceFolder", json!({"path":folder})).unwrap();
    h.app.run("ingest.pause", json!({})).unwrap();
    let id = h.app.import_shell.state["id"].clone();
    h.app.caches.ingest_next_pump = f64::MAX;
    assert!(h.step_until(deadline, |h| enabled(h, "importShell:resume") && enabled(h, "importShell:cancel")));
    let arrived = h.app.session.catalog.len();
    let result = h.request("ui.clickWidget", json!({"id":"importShell:cancel"}), deadline);
    assert_eq!(result["ok"], true, "{result}");
    let state = h.app.session.execute("ingest.state", &json!({})).unwrap();
    assert_eq!(state["last"]["id"], id);
    assert_eq!(state["last"]["status"], "cancelled");
    assert!(h.app.session.catalog.len() >= arrived && arrived >= 8, "cancel kept photos already in the catalog");
    assert_eq!(h.app.import_shell.state["last"]["status"], "cancelled", "shell does not show stale active controls");
    assert!(h.step_until(deadline, |h| enabled(h, "importShell:resumeLast")));
    let result = h.request("ui.clickWidget", json!({"id":"importShell:resumeLast"}), deadline);
    assert_eq!(result["ok"], true, "{result}");
    assert!(
        h.step_until(deadline, |h| h.app.import_shell.state["last"]["id"] == id && h.app.import_shell.state["last"]["status"] == "finished"),
        "resume of the explicit cancelled receipt completed the same import"
    );
}

#[test]
fn legacy_picker_without_path_never_uses_the_default_database() {
    let services = Services { pick_files: Some(Box::new(Vec::new)), ..Default::default() };
    let mut app = LightcraftApp::new(lightcraft_engine::Session::new(), services);
    let before = app.session.catalog.revision;
    app.run("file.importTeststrip", json!({})).unwrap();
    assert_eq!(app.session.catalog.revision, before);
    assert!(!app.import_shell.legacy_running());
}

#[test]
fn in_place_completion_names_excluded_videos_without_claiming_pairing() {
    // Authored file-scope fixture. The MOV placeholders are not decoded,
    // and no same-stem Apple pairing/asset identity is inferred.
    let files = SyntheticLibrary::with_photos("shell-in-place-motion-scope", 1);
    let still = &files.paths()[0];
    let folder = still.parent().unwrap();
    let related = still.with_extension("MOV");
    let unrelated = folder.join("unrelated.mov");
    let other = folder.join("notes.txt");
    std::fs::write(&related, b"motion extension fixture").unwrap();
    std::fs::write(&unrelated, b"unrelated extension fixture").unwrap();
    std::fs::write(&other, b"other").unwrap();
    let sizes = [still.clone(), related, unrelated, other].map(|p| {
        let size = p.metadata().unwrap().len();
        (p, size)
    });
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::new().with_fs(), Services::default()), [1100.0, 700.0], 1.0);
    h.app.run("file.addInPlaceFolder", json!({"path":folder})).unwrap();
    assert!(h.step_until(Duration::from_secs(30), |h| h.app.import_shell.state["last"]["status"] == "finished" && h.app.session.catalog.len() == 1));
    let state = h.app.session.execute("ingest.state", &json!({})).unwrap();
    let last = &state["last"];
    assert_eq!(last["found"], 1);
    assert_eq!(last["added"], 1);
    assert_eq!(last["refused"], 0);
    assert_eq!(last["videos"], 2);
    assert_eq!(last["other"], 1);
    let id = last["id"].clone();
    let receipt = h.app.session.execute("ingest.report", &json!({"id":id})).unwrap();
    assert_eq!(receipt["videos"], 2);
    assert_eq!(receipt["other"], 1);
    assert_eq!(receipt["refusedFiles"], json!([]));
    let text = h.app.session.execute("ingest.report", &json!({"id":id,"format":"text"})).unwrap();
    assert!(
        text["text"]
            .as_str()
            .unwrap()
            .contains("Not photos (not added as photos; left in place by this import): 2 videos, 0 sidecars, 0 hidden files, 1 other files")
    );
    let expected = "2 videos not added; left in place by this import";
    assert_eq!(super::video_scope_notice(&receipt).as_deref(), Some(expected));
    let toast = h.app.ui.toast.as_ref().map(|t| t.0.as_str()).unwrap_or_default();
    assert!(toast.contains(expected), "{toast}");
    let all = h.app.session.catalog.photos().collect::<Vec<_>>();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].file_name, "a.png");
    let lightcraft_catalog::Source::File { path } = &all[0].source else { panic!("expected file original") };
    assert_eq!(std::fs::canonicalize(path).unwrap(), std::fs::canonicalize(still).unwrap());
    for (p, size) in sizes {
        assert_eq!(p.metadata().unwrap().len(), size);
    }
}

#[test]
fn in_place_video_scope_notice_uses_only_positive_video_count() {
    assert_eq!(super::video_scope_notice(&json!({})), None);
    assert_eq!(super::video_scope_notice(&json!({"videos":0,"other":9,"unsupported":4})), None);
    assert_eq!(super::video_scope_notice(&json!({"videos":1,"other":9})).as_deref(), Some("1 video not added; left in place by this import"));
    assert_eq!(super::video_scope_notice(&json!({"videos":2})).as_deref(), Some("2 videos not added; left in place by this import"));
}

// Use clipped shapes rather than painted_text(): the latter can contain a
// complete galley even when the scroll area's clip hides it. In particular,
// there are two copies of the count and movie labels (Last import and Receipt).
fn visible_receipt_text_in(shape: &egui::Shape, clip: egui::Rect, screen: egui::Rect, words: &str, below: f32) -> Option<egui::Rect> {
    match shape {
        egui::Shape::Text(t) if t.galley.text() == words => {
            let bounds = t.visual_bounding_rect();
            (!t.galley.elided
                && bounds.is_positive()
                && bounds.top() >= below
                && screen.contains_rect(bounds)
                && clip.expand(1.0).contains_rect(bounds))
            .then_some(bounds)
        }
        egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| visible_receipt_text_in(shape, clip, screen, words, below)),
        egui::Shape::PaintChunk(chunk) => chunk.iter().find_map(|shape| visible_receipt_clipped_text(shape, clip, screen, words, below)),
        _ => None,
    }
}

// ClippedShape's clip is in the transformed target space. Do not use
// untransformed galley coordinates as a visibility witness for a transformed
// shape, including the clipped children inside a framework PaintChunk.
fn visible_receipt_clipped_text(
    shape: &egui::epaint::ClippedShape,
    outer_clip: egui::Rect,
    screen: egui::Rect,
    words: &str,
    below: f32,
) -> Option<egui::Rect> {
    if shape.transform_after_tessellation != egui::emath::TSTransform::IDENTITY {
        return None;
    }
    visible_receipt_text_in(&shape.shape, outer_clip.intersect(shape.clip_rect), screen, words, below)
}

fn visible_receipt_text(h: &Headless, words: &str, below: f32) -> Option<egui::Rect> {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
    h.view.shapes.iter().find_map(|shape| visible_receipt_clipped_text(shape, screen, screen, words, below))
}

type ImportPhysicalMark =
    (lightcraft_catalog::PhotoId, lightcraft_catalog::Source, lightcraft_catalog::Flag, u8, Option<lightcraft_catalog::ColorLabel>, bool);

fn import_physical_marks(h: &Headless) -> Vec<ImportPhysicalMark> {
    h.app.session.catalog.photos().map(|p| (p.id, p.source.clone(), p.flag, p.rating, p.label, p.deleted)).collect()
}

fn assert_motion_history_collapsed(h: &Headless, id: u64) {
    // A genuine saved receipt exists, but its expanded history row is not
    // participating in this paint. Identical summary text below the selected
    // heading cannot accidentally be borrowed from a history row.
    assert!(h.app.import_shell.history.iter().any(|row| row["id"].as_u64() == Some(id)));
    let row = format!("importShell:receipt:{id}");
    assert!(
        !h.app.widgets.iter().any(|(name, _)| name == &row) && !h.app.widget_hits.iter().any(|(name, _)| name == &row),
        "Saved imports must remain collapsed for this actual receipt visibility witness"
    );
}

fn assert_selected_receipt_body_visible(h: &Headless, id: u64) {
    assert_motion_history_collapsed(h, id);
    let heading = visible_receipt_text(h, &format!("Receipt {id}"), 0.0);
    assert!(heading.is_some(), "actual selected receipt heading must be visible");
    let heading = heading.unwrap_or(egui::Rect::NOTHING);
    let counts = visible_receipt_text(h, "1 found  •  1 added  •  0 already here  •  0 refused", heading.bottom() - 1.0);
    assert!(counts.is_some(), "selected receipt count body clipped at {:?}; heading {heading:?}", h.size);
    let counts = counts.unwrap_or(egui::Rect::NOTHING);
    assert!(
        visible_receipt_text(h, "2 videos not added; left in place by this import", counts.bottom() - 1.0).is_some(),
        "selected receipt movie scope (not the earlier Last import row) must be fully visible at {:?}",
        h.size
    );
}

fn assert_open_last_motion_summary(h: &Headless) -> (u64, Vec<ImportPhysicalMark>) {
    let last = &h.app.import_shell.state["last"];
    let id = last["id"].as_u64();
    assert!(id.is_some(), "finished import must have its actual receipt id");
    let id = id.unwrap_or_default();
    assert_eq!(last["found"], 1);
    assert_eq!(last["added"], 1);
    assert_eq!(last["refused"], 0);
    assert_eq!(last["videos"], 2);
    assert_eq!(last["other"], 1);
    assert!(h.app.import_shell.receipt.is_none());
    assert_motion_history_collapsed(h, id);
    assert!(visible_receipt_text(h, "2 videos not added; left in place by this import", 0.0).is_some(), "Last import scope is visible");
    assert!(h.app.widget_hits.iter().any(|(id, hit)| id == "importShell:lastReceipt" && hit.enabled && hit.interact_rect.is_positive()));
    let before = import_physical_marks(h);
    assert_eq!(before.len(), 1);
    assert_eq!((before[0].2, before[0].3, before[0].4, before[0].5), (lightcraft_catalog::Flag::None, 0, None, false));
    (id, before)
}

fn open_last_motion_receipt(h: &mut Headless, id: u64, deadline: Duration) -> serde_json::Value {
    let reply = h.request("ui.clickWidget", json!({"id":"importShell:lastReceipt"}), deadline);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(h.step_until(deadline, |h| h.app.import_shell.receipt.as_ref().is_some_and(|r| r["id"].as_u64() == Some(id))
        && h.app.import_shell.history_job.is_none()));
    assert!(h.settle(deadline));
    let receipt = h.app.import_shell.receipt.as_ref();
    assert!(receipt.is_some(), "selected receipt must remain available after settling");
    let absent = serde_json::Value::Null;
    let receipt = receipt.unwrap_or(&absent);
    assert_eq!(receipt["videos"], 2);
    assert_eq!(receipt["other"], 1);
    assert_eq!(receipt["refusedFiles"], json!([]));
    receipt.clone()
}

#[test]
fn selecting_motion_receipt_shows_body_in_normal_and_compact_import_activity() {
    // Reproduce the actual route: open activity before importing, so its
    // initially small, retained window size is not accidentally bypassed.
    let files = SyntheticLibrary::with_photos("shell-selected-motion-receipt", 1);
    let still = &files.paths()[0];
    let folder = still.parent().unwrap();
    let related = still.with_extension("MOV");
    let unrelated = folder.join("unrelated.mov");
    let other = folder.join("notes.txt");
    std::fs::write(&related, b"motion extension fixture").unwrap();
    std::fs::write(&unrelated, b"unrelated extension fixture").unwrap();
    std::fs::write(&other, b"other").unwrap();
    let sizes = [still.clone(), related, unrelated, other].map(|p| {
        let size = p.metadata().unwrap().len();
        (p, size)
    });
    let deadline = Duration::from_secs(30);
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::new().with_fs(), Services::default()), [1400.0, 900.0], 1.0);
    h.app.run("view.importActivity", json!({})).unwrap();
    assert!(h.step_until(deadline, |h| h.app.import_shell.history_loaded && h.app.import_shell.history_job.is_none()));
    assert!(h.settle(deadline));
    assert!(h.app.import_shell.open);

    h.app.run("file.addInPlaceFolder", json!({"path":folder})).unwrap();
    assert!(h.step_until(deadline, |h| h.app.import_shell.state["last"]["status"] == "finished" && h.app.session.catalog.len() == 1));
    assert!(h.step_until(deadline, |h| h.app.import_shell.history_job.is_none()));
    assert!(h.settle(deadline));

    let (id, before) = assert_open_last_motion_summary(&h);
    let selected = open_last_motion_receipt(&mut h, id, deadline);

    // No scroll input. The candidate must make the detail it opened visible.
    assert_selected_receipt_body_visible(&h, id);
    h.size = egui::vec2(900.0, 560.0);
    assert!(h.settle(deadline));
    assert_eq!(h.app.import_shell.receipt.as_ref(), Some(&selected));
    assert_selected_receipt_body_visible(&h, id);
    assert_eq!(import_physical_marks(&h), before);
    for (path, size) in sizes {
        assert_eq!(path.metadata().unwrap().len(), size);
    }
}

fn import_click(h: &mut Headless, id: &str, deadline: Duration) {
    let reply = h.request("ui.clickWidget", json!({"id":id}), deadline);
    assert_eq!(reply["ok"], true, "{reply}");
}

fn import_scroll(h: &mut Headless, dy: f32, deadline: Duration) {
    let reply = h.request("ui.move", json!({"x":200.0,"y":300.0}), deadline);
    assert_eq!(reply["ok"], true, "{reply}");
    let reply = h.request("ui.scroll", json!({"dy":dy,"source":"trackpad","unit":"point"}), deadline);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(h.settle(deadline));
}

fn import_hit(h: &Headless, id: &str) -> Option<egui::Rect> {
    h.app.widget_hits.iter().find_map(|(name, hit)| (name == id && hit.enabled && hit.interact_rect.is_positive()).then_some(hit.interact_rect))
}

fn full_import_hit(h: &Headless, id: &str) -> bool {
    let raw = h.app.widgets.iter().find_map(|(name, rect)| (name == id).then_some(*rect));
    let clipped = import_hit(h, id);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
    raw.is_some_and(|rect| rect.is_positive() && screen.contains_rect(rect) && clipped.is_some_and(|hit| hit.expand(0.5).contains_rect(rect)))
}

fn assert_history_receipt_summary_visible(h: &Headless, id: u64) {
    // The saved history remains expanded. Require the exact selected heading
    // and adjacent summary, not identical labels painted in a distant row.
    let heading = visible_receipt_text(h, &format!("Receipt {id}"), 0.0);
    assert!(heading.is_some(), "actual selected saved receipt heading clipped at {:?}", h.size);
    let heading = heading.unwrap_or(egui::Rect::NOTHING);
    let count = visible_receipt_text(h, "1 found  •  1 added  •  0 already here  •  0 refused", heading.bottom() - 1.0);
    assert!(count.is_some_and(|rect| rect.top() - heading.bottom() <= 25.0), "adjacent selected count clipped at {:?}", h.size);
    let count = count.unwrap_or(egui::Rect::NOTHING);
    let scope = visible_receipt_text(h, "2 videos not added; left in place by this import", count.bottom() - 1.0);
    assert!(scope.is_some_and(|rect| rect.top() - count.bottom() <= 25.0), "adjacent selected motion scope clipped at {:?}", h.size);
}

fn add_saved_history_folder(h: &mut Headless, files: &SyntheticLibrary, expected_count: usize, videos: u64, deadline: Duration) -> u64 {
    let folder = files.paths().first().and_then(|p| p.parent());
    assert!(folder.is_some());
    let path = folder.and_then(|p| p.to_str()).unwrap_or_default();
    assert!(!path.is_empty());
    let result = h.app.run("file.addInPlaceFolder", json!({"path":path}));
    assert!(result.is_ok(), "{result:?}");
    assert!(h.step_until(deadline, |h| h.app.import_shell.state["last"]["status"] == "finished" && h.app.session.catalog.len() == expected_count));
    assert!(h.step_until(deadline, |h| h.app.import_shell.history_job.is_none()));
    assert!(h.settle(deadline));
    let last = &h.app.import_shell.state["last"];
    let id = last["id"].as_u64();
    assert!(id.is_some());
    assert_eq!(last["added"], 1);
    assert_eq!(last["found"], 1);
    assert_eq!(last["refused"], 0);
    assert_eq!(last["videos"], videos);
    assert_eq!(last["other"], 1);
    id.unwrap_or_default()
}

fn assert_all_saved_history_originals(h: &Headless, before: &[ImportPhysicalMark], last: u64) {
    assert_eq!(import_physical_marks(h), before);
    assert_eq!(h.app.import_shell.state["last"]["id"].as_u64(), Some(last));
    assert_eq!(h.app.import_shell.state["last"]["videos"], 0);
}

fn saved_history_fixture_sizes(libraries: &[SyntheticLibrary; 4]) -> Vec<(std::path::PathBuf, u64)> {
    let mut file_sizes = Vec::new();
    for (i, files) in libraries.iter().enumerate() {
        let first = files.paths().first();
        assert!(first.is_some());
        let still = first.cloned().unwrap_or_default();
        let folder = still.parent();
        assert!(folder.is_some(), "authored fixture parent");
        let folder = folder.unwrap_or(std::path::Path::new(""));
        let notes = folder.join("notes.txt");
        assert!(std::fs::write(&notes, b"other file").is_ok());
        let mut paths = vec![still.clone(), notes];
        if i == 0 {
            let related = still.with_extension("MOV");
            let unrelated = folder.join("unrelated.mov");
            assert!(std::fs::write(&related, b"motion extension fixture").is_ok());
            assert!(std::fs::write(&unrelated, b"unrelated motion extension fixture").is_ok());
            paths.extend([related, unrelated]);
        }
        for path in paths {
            let size = path.metadata();
            assert!(size.is_ok());
            file_sizes.push((path, size.map_or(0, |m| m.len())));
        }
    }
    file_sizes
}

fn reveal_oldest_history_row(h: &mut Headless, oldest: u64, deadline: Duration) -> (String, String) {
    import_click(h, "importShell:history", deadline);
    assert!(h.step_until(deadline, |h| h.app.import_shell.history_job.is_none() && h.app.import_shell.history.len() == 4));
    assert!(h.settle(deadline));
    let old_widget = format!("importShell:receipt:{oldest}");
    assert!(h.app.import_shell.receipt.is_none());
    assert!(import_hit(h, &old_widget).is_none());
    import_click(h, "importShell:historyDisclosure", deadline);
    assert!(h.settle(deadline));
    let disclosure = import_hit(h, "importShell:historyDisclosure");
    assert!(disclosure.is_some());
    let disclosure = disclosure.unwrap_or(egui::Rect::NOTHING);
    let old_title = format!("Import {oldest}: finished");
    assert!(visible_receipt_text(h, &old_title, 0.0).is_none(), "older row must start outside the visible window");

    import_scroll(h, -440.0, deadline);
    import_scroll(h, -440.0, deadline);
    let post = import_hit(h, "importShell:historyDisclosure");
    assert!(post.is_none_or(|rect| disclosure.top() - rect.top() >= 24.0), "actual prior scroll must move disclosure");
    assert!(full_import_hit(h, &old_widget), "older button not fully reachable");
    let title = visible_receipt_text(h, &old_title, 0.0);
    assert!(title.is_some(), "oldest saved row must actually paint after scrolling");
    let title = title.unwrap_or(egui::Rect::NOTHING);
    assert!(
        visible_receipt_text(h, "2 videos not added; left in place by this import", title.bottom() - 1.0).is_some(),
        "old row scope must actually paint"
    );

    (old_widget, old_title)
}

#[test]
fn selecting_scrolled_saved_motion_receipt_reveals_once_and_preserves_manual_scroll() {
    // Four actual imports, oldest with scope and newest without; never inject
    // a fake receipt or an egui scroll offset. Keep all physical marks.
    let libraries = [
        SyntheticLibrary::with_photos("shell-saved-motion-first", 1),
        SyntheticLibrary::with_dimensions("shell-saved-motion-second", 1, [65, 49]),
        SyntheticLibrary::with_dimensions("shell-saved-motion-third", 1, [66, 49]),
        SyntheticLibrary::with_dimensions("shell-saved-motion-fourth", 1, [67, 49]),
    ];
    let file_sizes = saved_history_fixture_sizes(&libraries);
    let deadline = Duration::from_secs(30);
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::new().with_fs(), Services::default()), [1400.0, 900.0], 1.0);
    let opened = h.app.run("view.importActivity", json!({}));
    assert!(opened.is_ok(), "{opened:?}");
    assert!(h.step_until(deadline, |h| h.app.import_shell.history_loaded && h.app.import_shell.history_job.is_none()));
    assert!(h.settle(deadline));
    let ids = libraries
        .iter()
        .enumerate()
        .map(|(i, files)| add_saved_history_folder(&mut h, files, i + 1, if i == 0 { 2 } else { 0 }, deadline))
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), 4);
    assert!(ids.windows(2).all(|p| p[0] < p[1]));
    let oldest = ids[0];
    let latest = ids[3];
    let before = import_physical_marks(&h);
    assert_eq!(before.len(), 4);
    assert!(before.iter().all(|p| (p.2, p.3, p.4, p.5) == (lightcraft_catalog::Flag::None, 0, None, false)));
    let (old_widget, old_title) = reveal_oldest_history_row(&mut h, oldest, deadline);

    import_click(&mut h, &old_widget, deadline);
    assert!(h.step_until(deadline, |h| h.app.import_shell.receipt.as_ref().is_some_and(|r| r["id"].as_u64() == Some(oldest))
        && h.app.import_shell.history_job.is_none()));
    assert!(h.settle(deadline));
    assert_history_receipt_summary_visible(&h, oldest);
    h.size = egui::vec2(900.0, 560.0);
    assert!(h.settle(deadline));
    assert_history_receipt_summary_visible(&h, oldest);
    assert_all_saved_history_originals(&h, &before, latest);

    // After the reveal, real manual scrolling may leave the selected summary.
    // Repainting and polling must not repeatedly snap back to Receipt.
    import_scroll(&mut h, -440.0, deadline);
    import_scroll(&mut h, -440.0, deadline);
    let selected_title = format!("Receipt {oldest}");
    assert!(visible_receipt_text(&h, &selected_title, 0.0).is_none(), "manual scroll must not be overridden by a persistent receipt reveal");
    assert!(h.settle(deadline));
    h.step();
    assert!(visible_receipt_text(&h, &selected_title, 0.0).is_none());
    assert!(h.app.import_shell.open, "manual scroll must leave the dialog open");
    assert!(full_import_hit(&h, &old_widget), "older history row must be reachable after manually scrolling away");
    assert!(visible_receipt_text(&h, &old_title, 0.0).is_some(), "older history row must actually paint after manually scrolling away");
    assert!(h.app.import_shell.receipt.as_ref().is_some_and(|r| r["id"].as_u64() == Some(oldest)));
    assert_all_saved_history_originals(&h, &before, latest);
    for (path, size) in file_sizes {
        assert_eq!(path.metadata().map(|m| m.len()).ok(), Some(size));
    }
}
