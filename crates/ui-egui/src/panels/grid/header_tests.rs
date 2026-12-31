use egui::{Rect, vec2};

use crate::{LightcraftApp, Services, headless::HeadlessView, i18n::Locale};

/// Issue #538: a breadcrumb opens its folder spelled as the path is, keeping a UNC share's leading
/// `\\` and giving a bare drive its root back.
#[test]
fn breadcrumbs_open_their_folder_as_spelled() {
    let to = |path: &str| super::crumbs(path).into_iter().map(|(name, to)| (name.to_string(), to)).collect::<Vec<_>>();
    let pairs = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
    assert_eq!(to("/Users/me/Pictures"), pairs(&[("Users", "/Users"), ("me", "/Users/me"), ("Pictures", "/Users/me/Pictures")]));
    assert_eq!(to(r"C:\Users\me"), pairs(&[("C:", r"C:\"), ("Users", r"C:\Users"), ("me", r"C:\Users\me")]));
    assert_eq!(to("C:/Users"), pairs(&[("C:", "C:/"), ("Users", "C:/Users")]));
    assert_eq!(to(r"\\server\share\photos"), pairs(&[("server", r"\\server"), ("share", r"\\server\share"), ("photos", r"\\server\share\photos")]));
    assert_eq!(to("relative/dir/"), pairs(&[("relative", "relative"), ("dir", "relative/dir")]));
    assert_eq!(to("/Fotos/día 1/写真"), pairs(&[("Fotos", "/Fotos"), ("día 1", "/Fotos/día 1"), ("写真", "/Fotos/día 1/写真")]));
    assert!(to("").is_empty() && to("/").is_empty() && to(r"\\").is_empty());
}

/// Issue #3776: one selected photo is counted in the header as two or more are ("1 selected · 3
/// photos"); with nothing selected the header shows the photo count alone.
#[test]
fn the_header_counts_a_single_selected_photo() {
    use lightcraft_catalog::{Op, Photo, Source};
    for (selected, folder) in [(0, false), (1, false), (2, false), (0, true), (1, true)] {
        let mut session = lightcraft_engine::Session::new();
        for i in 0..3 {
            let id = session.catalog.alloc_photo_id();
            let p = Photo::new(id, Source::File { path: format!("/pics/{i}.jpg") }, "x.jpg", "JPEG", 60, 40, "2026-01-01T10:00:00");
            session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        }
        session.selection.ids = session.catalog.photos().take(selected).map(|p| p.id).collect();
        if folder {
            // a Local folder view: the same count, in the breadcrumb header
            session.source = lightcraft_engine::LibrarySource::Folder;
            session.browse = Some(lightcraft_engine::Browse { path: "/pics".into(), subfolders: false });
        }
        let mut app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
        app.ui.view = crate::state::ViewMode::PhotoGrid;
        let mut h = crate::headless::Headless::new(app, [1400.0, 900.0], 1.0);
        h.step();
        h.step();
        assert_eq!(h.app.session.selection.ids.len(), selected, "the selection is kept");
        let has = |id: &str| h.app.widgets.iter().any(|(w, _)| w == id);
        assert!(has("grid:count") && has("grid:folderHeader") == folder, "folder {folder}: {:?}", h.app.widgets);
        let photos = crate::panels::chips::count_text(h.app.session.visible_cloned().len(), h.app.session.source_total(), false);
        assert!(folder || photos == "3 photos", "{photos}");
        let expected = if selected == 0 { photos } else { format!("{selected} selected · 0 B known ({selected} sizes unknown) · {photos}") };
        if !folder {
            assert!(
                h.step_until(HEADER_TIMEOUT, |h| h.painted_text().iter().any(|s| s == "3 photographs · 3 original files")),
                "source count is actual original paths independent of selection"
            );
            assert!(!h.painted_text().iter().any(|s| s.contains("selected ·")), "selection summary belongs in the subtitle's tooltip");
        }
        assert_header(&mut h, &expected);
        if selected == 0 {
            assert!(!h.painted_text().iter().any(|s| s.contains("selected ·")), "nothing selected, no count");
        }
    }
    // a language whose word for "selected" agrees with the number reads "noun: number", right for one as for many
    for (locale, expected) in [(Locale::Es, "Seleccionadas: 1 · x"), (Locale::PtBr, "Selecionadas: 1 · x"), (Locale::Sv, "Markerade: 1 · x")] {
        crate::i18n::set_language(locale);
        let one = crate::i18n::tr_format!("{sel_n} selected · {counted}", sel_n = 1, counted = "x");
        crate::i18n::set_language(Locale::En);
        assert_eq!(one, expected, "{locale:?}");
    }
}

/// Three disposable catalogue records, two visible exposures. The files are
/// authored metadata fixtures; none of these paths names a user original.
fn paired_header_app(folder: bool) -> (crate::headless::Headless, [lightcraft_catalog::PhotoId; 3]) {
    use lightcraft_catalog::{Flag, MediaKind, Op, Photo, Source};
    let mut session = lightcraft_engine::Session::new();
    let ids = [session.catalog.alloc_photo_id(), session.catalog.alloc_photo_id(), session.catalog.alloc_photo_id()];
    for (id, name, format, kind, flag, bytes) in [
        (ids[0], "PAIR.DNG", "DNG", MediaKind::Raw, Flag::Reject, 614_918),
        (ids[1], "PAIR.JPG", "JPEG", MediaKind::Image, Flag::Pick, 25_180),
        (ids[2], "OTHER.JPG", "JPEG", MediaKind::Image, Flag::None, 20_000),
    ] {
        let captured = "2026-01-01T10:00:00";
        let mut photo = Photo::new(id, Source::File { path: format!("/synthetic-grid-header/{name}") }, name, format, 6000, 4000, captured);
        photo.kind = kind;
        photo.captured = Some(captured.into());
        photo.flag = flag;
        photo.file_size = bytes;
        session.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
    }
    assert!(!session.catalog.settings().pairs);
    assert_eq!(session.catalog.shown_for(ids[1]), ids[0]);
    if folder {
        session.source = lightcraft_engine::LibrarySource::Folder;
        session.browse = Some(lightcraft_engine::Browse { path: "/synthetic-grid-header".into(), subfolders: false });
    }
    let mut app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
    app.ui.view = crate::state::ViewMode::PhotoGrid;
    let mut h = crate::headless::Headless::new(app, [1600.0, 900.0], 1.0);
    h.step();
    h.step();
    let visible = h.app.session.visible_cloned();
    assert_eq!(visible.len(), 2, "the fixture is really paired");
    assert!(visible.contains(&ids[0]) && visible.contains(&ids[2]) && !visible.contains(&ids[1]));
    (h, ids)
}

const HEADER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

fn header_command(h: &mut crate::headless::Headless, command: &str, params: serde_json::Value) {
    let r = h.request("ui.menu.invoke", serde_json::json!({"command": command, "params": params}), HEADER_TIMEOUT);
    assert_eq!(r["ok"], true, "{command}: {r}");
    h.step();
}

fn assert_header(h: &mut crate::headless::Headless, wanted: &str) {
    h.step();
    let count = crate::control::widget_rect(&h.app, "grid:count").expect("the real grid header was painted");
    if !h.painted_text().iter().any(|text| text.contains(wanted)) {
        // The editorial subtitle is quiet by default. Its exact selection
        // summary is still available via a real pointer hover, not model text.
        let p = count.center();
        let reply = h.request("ui.move", serde_json::json!({"x":p.x,"y":p.y}), HEADER_TIMEOUT);
        assert_eq!(reply["ok"], true);
        assert!(
            h.step_until(HEADER_TIMEOUT, |h| h.painted_text().iter().any(|text| text.contains(wanted))),
            "wanted {wanted:?} in the actual painted subtitle or tooltip: {:?}",
            h.painted_text()
        );
    }
}

fn assert_pair_marks(h: &crate::headless::Headless, ids: [lightcraft_catalog::PhotoId; 3]) {
    use lightcraft_catalog::Flag;
    let cat = &h.app.session.catalog;
    for (id, flag, bytes) in [(ids[0], Flag::Reject, 614_918), (ids[1], Flag::Pick, 25_180), (ids[2], Flag::None, 20_000)] {
        let p = cat.photo(id).unwrap();
        assert_eq!((p.flag, p.deleted, p.file_size), (flag, false, bytes), "original record {id:?}");
    }
}

/// The header measures selected cards and exact selected records separately.
/// Neither a selection count nor its byte sum determines any command's scope.
#[test]
fn paired_library_header_counts_visible_exposures_and_selected_records_separately() {
    use lightcraft_engine::SelectionState;
    use serde_json::json;
    for folder in [false, true] {
        let (mut h, ids @ [raw, jpeg, other]) = paired_header_app(folder);
        let select = |h: &mut crate::headless::Headless, selected: &[lightcraft_catalog::PhotoId], active| {
            header_command(h, "library.select", json!({"ids": selected, "active": active}));
            assert_eq!(h.app.session.selection.ids.as_slice(), selected);
            assert_eq!(h.app.session.active(), Some(active));
        };

        // Import may select every physical record. Only two cards are visible.
        select(&mut h, &ids, raw);
        assert_header(&mut h, "2 exposures selected · 3 records · 660098 B · 2 photos");
        assert_eq!(h.app.session.selection.ids.as_slice(), &ids);

        // A real Select All key chooses visible cards, not their hidden original.
        let r = h.request("ui.key", json!({"key":"A","cmd":true}), HEADER_TIMEOUT);
        assert_eq!(r["ok"], true, "{r}");
        h.step();
        let selected = h.app.session.visible_cloned();
        assert_eq!(h.app.session.selection.ids.as_slice(), selected.as_slice());
        assert_header(&mut h, "2 exposures selected · 2 records · 634918 B · 2 photos");

        // Explicitly selecting both members of a single exposure is still one
        // selected card; the byte sum includes precisely those two records.
        select(&mut h, &[raw, jpeg], raw);
        assert_header(&mut h, "1 exposure selected · 2 records · 640098 B · 2 photos");
        assert_eq!(h.app.selection_state(raw), SelectionState::Active);
        assert_eq!(h.app.selection_state(other), SelectionState::NotSelected);
        assert_eq!(h.app.session.selection.ids.as_slice(), &[raw, jpeg]);

        // Link policy does not change what was selected or the selected-record
        // size; it belongs to the action, not this display.
        for on in [false, true] {
            header_command(&mut h, "library.pairs", json!({"on":on}));
            select(&mut h, &[raw], raw);
            assert_header(&mut h, "1 exposure selected · 1 record · 614918 B · 2 photos");
            assert_eq!(h.app.session.selection.ids.as_slice(), &[raw]);
        }

        // An exact hidden original may be selected via automation. Do not
        // manufacture a visible RAW card selection or silently rewrite the ID.
        header_command(&mut h, "library.pairs", json!({"on":false}));
        select(&mut h, &[jpeg], jpeg);
        assert_header(&mut h, "1 hidden original selected · 25180 B · 2 photos");
        assert_eq!(h.app.selection_state(raw), SelectionState::NotSelected);
        assert_eq!(h.app.selection_state(other), SelectionState::NotSelected);
        assert_eq!(h.app.session.selection.ids.as_slice(), &[jpeg]);
        assert_pair_marks(&h, ids);
    }
}

// The placeholder of a genuinely painted photo must still have the actual
// theme-aware active ring. Check paint, not just SelectionState.
fn header_card_strokes(h: &crate::headless::Headless, id: lightcraft_catalog::PhotoId) -> Vec<(f32, egui::Color32)> {
    let name = format!("thumb:{}", id.0);
    let cell = h.app.widgets.iter().find(|(w, _)| w == &name).expect("actual visible card").1;
    assert!(h.app.canvas_rect.expect("grid drawn").intersects(cell));
    h.view
        .painted_shapes()
        .iter()
        .filter_map(|s| match s {
            egui::epaint::Shape::Rect(r)
                if r.stroke.width > 0.0 && r.stroke_kind == egui::StrokeKind::Outside && (r.rect.center() - cell.center()).length() < 0.5 =>
            {
                Some((r.stroke.width, r.stroke.color))
            }
            _ => None,
        })
        .collect()
}

fn assert_header_active_ring(h: &crate::headless::Headless, id: lightcraft_catalog::PhotoId) {
    let p = crate::theme::ShellPalette::current(&h.view.ctx);
    assert_eq!(h.app.selection_state(id), lightcraft_engine::SelectionState::Active);
    assert_eq!(header_card_strokes(h, id), vec![(2.0, p.accent), (1.0, p.background)]);
}

/// Empty ordered IDs have a real, action-bearing active fallback. Changing
/// only that active ID must also invalidate the warm summary's cached totals.
#[test]
fn active_only_selection_header_counts_the_implicit_fallback() {
    use serde_json::json;
    let (mut h, ids @ [raw, jpeg, other]) = paired_header_app(false);
    for (active, inactive, expected) in [
        (raw, other, "1 exposure selected · 1 record · 614918 B · 2 photos"),
        (other, raw, "1 selected · 20000 B · 2 photos"),
        (raw, other, "1 exposure selected · 1 record · 614918 B · 2 photos"),
    ] {
        header_command(&mut h, "library.select", json!({"ids":[],"active":active}));
        assert_header(&mut h, expected);
        assert!(h.app.session.selection.ids.is_empty(), "the header must not manufacture ordered IDs");
        assert_eq!(h.app.session.selection.active, Some(active));
        assert_eq!(h.app.session.selected(), vec![active]);
        assert_eq!(h.app.session.visible_selected(), vec![active]);
        assert_header_active_ring(&h, active);
        assert!(header_card_strokes(&h, inactive).is_empty(), "the previously active card has no ring");
        assert!(!h.app.widgets.iter().any(|(w, _)| w == &format!("thumb:{}", jpeg.0)), "companion remains folded");
        assert_pair_marks(&h, ids);
    }
}

/// The visible active cursor can be separate from the exact ordered selection.
/// It is visibly active, but cannot be counted as an action-bearing record.
#[test]
fn hidden_original_selection_header_distinguishes_a_separate_active_exposure() {
    use serde_json::json;
    let (mut h, ids @ [raw, jpeg, other]) = paired_header_app(false);
    header_command(&mut h, "library.select", json!({"ids":[jpeg],"active":raw}));
    assert_header(&mut h, "1 hidden original selected");
    let painted = h.painted_text();
    let header = painted.iter().find(|s| s.contains("1 hidden original selected")).expect("actual selection header");
    assert!(header.contains("active exposure") && header.contains("25180 B") && header.contains("2 photos"), "{header}");
    assert!(!header.contains("1 exposure selected") && !header.contains("614918 B") && !header.contains("640098 B"), "{header}");
    assert_eq!(h.app.session.selection.ids.as_slice(), &[jpeg]);
    assert_eq!(h.app.session.selection.active, Some(raw));
    assert_eq!(h.app.session.selected(), vec![jpeg], "active cursor is not an implicit target with nonempty ordered IDs");
    assert!(h.app.session.visible_selected().is_empty(), "hidden exact selection must not become a visible gesture target");
    assert_header_active_ring(&h, raw);
    assert!(header_card_strokes(&h, other).is_empty());
    assert!(!h.app.widgets.iter().any(|(w, _)| w == &format!("thumb:{}", jpeg.0)), "companion remains folded");
    assert_pair_marks(&h, ids);

    // The exact same physical selection, with the active cursor also hidden.
    // Do not keep stale wording for a visible active exposure.
    header_command(&mut h, "library.select", json!({"ids":[jpeg],"active":jpeg}));
    assert_header(&mut h, "1 hidden original selected · 25180 B · 2 photos");
    assert!(!h.painted_text().iter().any(|s| s.contains("active exposure") && s.contains("hidden original selected")));
    assert_eq!(h.app.session.selection.ids.as_slice(), &[jpeg]);
    assert_eq!(h.app.session.selection.active, Some(jpeg));
    assert_eq!(h.app.session.selected(), vec![jpeg]);
    assert!(h.app.session.visible_selected().is_empty());
    assert!(header_card_strokes(&h, raw).is_empty());
    assert_pair_marks(&h, ids);
}

/// Reuse the same warm header while a real capture-time edit splits and rejoins
/// the pair. The recorded byte sum and exact selected RAW remain unchanged.
#[test]
fn paired_selection_summary_refreshes_on_pair_topology_and_square_grid_navigation() {
    use lightcraft_catalog::Op;
    use serde_json::json;
    let (mut h, ids @ [raw, jpeg, _]) = paired_header_app(false);
    header_command(&mut h, "library.select", json!({"ids":[raw],"active":raw}));
    assert_header(&mut h, "1 exposure selected · 1 record · 614918 B · 2 photos");

    h.app.session.catalog.apply(Op::SetCaptured { id: jpeg, captured: Some("2026-01-02T10:00:00".into()) }).unwrap();
    assert_header(&mut h, "1 selected · 614918 B · 3 photos");
    assert_eq!(h.app.session.selection.ids.as_slice(), &[raw]);

    h.app.session.catalog.apply(Op::SetCaptured { id: jpeg, captured: Some("2026-01-01T10:00:00".into()) }).unwrap();
    header_command(&mut h, "view.squareGrid", json!({}));
    assert_eq!(h.app.ui.view, crate::state::ViewMode::SquareGrid);
    assert_header(&mut h, "1 exposure selected · 1 record · 614918 B · 2 photos");
    assert_eq!(h.app.session.selection.ids.as_slice(), &[raw]);
    assert_pair_marks(&h, ids);
}

/// The menu advertises a generic action, not a count borrowed from the
/// catalogue selection. The actual Delete/rename authorities are unchanged.
#[test]
fn paired_file_menu_advertises_generic_actions() {
    use serde_json::{Value, json};
    let (mut h, ids @ [raw, jpeg, _]) = paired_header_app(false);
    fn item<'a>(tree: &'a Value, id: &str) -> Option<&'a Value> {
        match tree {
            Value::Object(_) if tree.get("id").and_then(Value::as_str) == Some(id) => Some(tree),
            Value::Object(values) => values.values().find_map(|v| item(v, id)),
            Value::Array(values) => values.iter().find_map(|v| item(v, id)),
            _ => None,
        }
    }
    for (on, selection, active) in [(false, vec![raw, jpeg], raw), (true, vec![raw], raw), (false, vec![jpeg], jpeg)] {
        header_command(&mut h, "library.pairs", json!({"on":on}));
        header_command(&mut h, "library.select", json!({"ids":selection,"active":active}));
        let menu = h.request("ui.menu.tree", json!({}), HEADER_TIMEOUT);
        assert_eq!(menu["ok"], true, "{menu}");
        let row = |id| item(&menu["result"], id).unwrap_or_else(|| panic!("missing menu item {id}"));
        assert_eq!(row("photo.delete")["label"], "Move to Recently Deleted…");
        assert_eq!(row("dialog.rename")["label"], "Rename…");
        assert_eq!(h.app.session.selection.ids.as_slice(), selection.as_slice());
    }
    assert_pair_marks(&h, ids);
}

/// Rename's existing preview already knows the real file total; the modal
/// must describe that plan rather than the count of selected records.
#[test]
fn paired_rename_dialog_counts_the_existing_preview_plan() {
    use serde_json::json;
    let (mut h, ids @ [raw, jpeg, _]) = paired_header_app(false);
    for (on, expected, names) in
        [(false, "1 file to rename", vec!["Renamed-001.DNG"]), (true, "2 files to rename", vec!["Renamed-001.DNG", "Renamed-001.JPG"])]
    {
        header_command(&mut h, "library.pairs", json!({"on":on}));
        header_command(&mut h, "library.select", json!({"ids":[raw],"active":raw}));
        header_command(&mut h, "dialog.rename", json!({"template":"Renamed-{seq:3}","start":1}));
        assert!(
            h.step_until(HEADER_TIMEOUT, |h| {
                let painted = h.painted_text();
                names.iter().all(|name| painted.iter().any(|text| text.as_str() == *name))
            }),
            "the real rename planner has painted its expected rows: {:?}",
            h.painted_text()
        );
        assert!(h.painted_text().iter().any(|text| text == expected), "actual planner total: {:?}", h.painted_text());
        let r = h.request("ui.key", json!({"key":"Escape"}), HEADER_TIMEOUT);
        assert_eq!(r["ok"], true, "{r}");
        h.step();
        assert!(h.app.ui.dialog.is_none());
        assert_eq!(h.app.session.selection.ids.as_slice(), &[raw]);
        assert_pair_marks(&h, ids);
        assert_eq!(h.app.session.catalog.photo(raw).unwrap().file_name, "PAIR.DNG");
        assert_eq!(h.app.session.catalog.photo(jpeg).unwrap().file_name, "PAIR.JPG");
    }
}

/// Every text the frame painted as it reads on screen (a cut one with its "…"), with where it was painted.
fn texts_painted(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
    match shape {
        egui::Shape::Text(text) => {
            let shown = text.galley.rows.iter().flat_map(|row| row.glyphs.iter().map(|g| g.chr)).collect();
            out.push((shown, text.visual_bounding_rect()));
        }
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts_painted(s, out)),
        _ => {}
    }
}

/// A library view's count too long for a narrow centre pane (German, at the narrowest the photo
/// area gets) is cut to stay inside the header, beside the title, and reads in full on hover.
#[test]
fn a_long_library_count_stays_inside_a_narrow_header() {
    for width in [crate::state::MIN_PHOTO_WIDTH, 590.0] {
        for scale in [1.0, 2.0] {
            let mut app = LightcraftApp::new(lightcraft_engine::Session::new(), Services::default());
            let ctx = egui::Context::default();
            crate::i18n::set_language(Locale::De);
            crate::theme::install_fonts(&ctx);
            crate::theme::apply(&ctx);
            let counted = crate::i18n::tr_format!("{matching} of {t} photos", matching = 123_456_789, t = 987_654_321);
            let cnt = crate::i18n::tr_format!("{sel_n} selected · {counted}", sel_n = 123_456_789, counted = counted);
            // the count's hover tip is the framework's: it needs the runtime installed, as a window has it
            let mut frame = |time: f64, events: Vec<egui::Event>| {
                let mut header = Rect::NOTHING;
                let mut raw = HeadlessView::raw_input(vec2(width, 300.0), scale, time, events);
                app.install_framework(&ctx);
                app.raw_input_hook(&ctx, &mut raw);
                let mut out = ctx.run_ui(raw, |ui| {
                    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                        header = super::library_header(&mut app, ui, &cnt);
                    });
                });
                out.textures_delta.clear();
                let mut texts = Vec::new();
                for shape in &out.shapes {
                    texts_painted(&shape.shape, &mut texts);
                }
                (texts, crate::widgets::take_registry(&ctx), header)
            };
            let (mut texts, mut widgets, mut header) = (Vec::new(), Vec::new(), Rect::NOTHING);
            for f in 0..3 {
                (texts, widgets, header) = frame(f as f64 / 60.0, vec![]);
            }
            let widget = |id: &str| widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r);
            let (Some(count), Some(title)) = (widget("grid:count"), widget("grid:title")) else { panic!("no count or title: {widgets:?}") };
            let at = format!("{width} {scale}");
            assert!(header.left() >= 0.0 && header.right() <= width, "{at}: header must not expand past the centre pane: {header:?}");
            assert!(header.contains_rect(count), "{at}: the count stays inside the header: {count:?} in {header:?}");
            assert!(
                title.right() <= count.left() || title.bottom() < count.top(),
                "{at}: title and count have distinct bounded space: {title:?} {count:?}"
            );
            for (i, (text, a)) in texts.iter().enumerate() {
                assert!(header.expand(1.0).contains_rect(*a), "{at}: {text:?} painted outside the header: {a:?}");
                for (other, b) in texts.iter().skip(i + 1) {
                    assert!(!a.intersects(*b), "{at}: {text:?} overlaps {other:?}");
                }
            }
            // cut where it doesn't fit, and in full on hover
            let fits = width > 500.0;
            assert_eq!(texts.iter().any(|(t, _)| *t == cnt), fits, "{at}: {texts:?}");
            let cut = cnt.split(" von ").next().unwrap_or_default();
            assert!(fits || texts.iter().any(|(t, _)| t.ends_with('…') && t.starts_with(cut)), "{at}: the count is cut at its end: {texts:?}");
            let mut shown = Vec::new();
            for f in 3..120 {
                let events = if f == 3 { vec![egui::Event::PointerMoved(count.center())] } else { vec![] };
                (shown, _, _) = frame(f as f64 / 60.0, events);
            }
            assert!(shown.iter().any(|(t, _)| *t == cnt), "{at}: the full count shows on hover: {shown:?}");
            crate::i18n::set_language(Locale::En);
        }
    }
}

fn text_bounds(shape: &egui::Shape, out: &mut Vec<Rect>) {
    match shape {
        egui::Shape::Text(text) => out.push(text.visual_bounding_rect()),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| text_bounds(s, out)),
        _ => {}
    }
}

#[test]
fn local_folder_header_text_and_controls_do_not_overlap() {
    for locale in [Locale::En, Locale::De, Locale::PtBr] {
        for width in [136.0, 200.0, 320.0, 590.0, 1100.0] {
            for scale in [1.0, 2.0] {
                for (path, local_n) in [
                    ("/Volumes/External drive/Photography archive/Trips and holidays/A very long folder name with many photographs to import", 2408),
                    ("/A very long folder name with many photographs to import", 2408),
                    (r"C:\Users\Photographer\Pictures\A very long folder name with many photographs to import", 2408),
                    ("/Pictures", 0),
                ] {
                    let mut app = LightcraftApp::new(lightcraft_engine::Session::new(), Services::default());
                    let browse = lightcraft_engine::Browse { path: path.into(), subfolders: false };
                    let ctx = egui::Context::default();
                    crate::i18n::set_language(locale);
                    crate::theme::install_fonts(&ctx);
                    crate::theme::apply(&ctx);
                    let counted = crate::i18n::tr_format!("{sel_n} selected · {counted}", sel_n = 2408, counted = "2408 photos");
                    let mut texts = Vec::new();
                    let mut widgets = Vec::new();
                    let mut header = Rect::NOTHING;
                    for frame in 0..3 {
                        let raw = HeadlessView::raw_input(vec2(width, 300.0), scale, frame as f64 / 60.0, vec![]);
                        let mut out = ctx.run_ui(raw, |ui| {
                            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                                header = super::folder_header(&mut app, ui, &browse, &[], local_n, &counted);
                                let (grid, _) = ui.allocate_exact_size(vec2(ui.available_width(), 100.0), egui::Sense::hover());
                                assert!(grid.top() >= header.bottom(), "wrapped controls must reserve space above the grid");
                            });
                        });
                        out.textures_delta.clear();
                        texts.clear();
                        for shape in &out.shapes {
                            text_bounds(&shape.shape, &mut texts);
                        }
                        widgets = crate::widgets::take_registry(&ctx);
                    }
                    crate::i18n::set_language(Locale::En);
                    assert!(header.left() >= 0.0 && header.right() <= width, "header must not expand past the centre pane: {header:?}");
                    let check = widgets.iter().find(|(id, _)| id == "check:includeSubfolders").unwrap().1;
                    assert!(widgets.iter().any(|(id, _)| id.starts_with("crumb:")));
                    assert_eq!(widgets.iter().any(|(id, _)| id == "button:addToLibrary"), local_n > 0);
                    for (id, rect) in &widgets {
                        assert!(header.contains_rect(*rect), "{locale:?} {width} {scale}: {id} outside header: {rect:?}");
                        if id.starts_with("crumb:") {
                            assert!(!rect.intersects(check), "breadcrumb overlaps Include subfolders");
                        }
                    }
                    for (i, a) in texts.iter().enumerate() {
                        assert!(header.expand(1.0).contains_rect(*a), "{locale:?} {width} {scale}: text outside header: {a:?}");
                        for b in texts.iter().skip(i + 1) {
                            assert!(!a.intersects(*b), "{locale:?} {width} {scale}: painted text overlaps: {a:?} / {b:?}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn compact_editorial_resize_keeps_mixed_physical_raw_jpeg_records_and_exposures() {
    let (mut h, ids) = paired_header_app(false);
    header_command(&mut h, "photo.rate", serde_json::json!({"ids":[ids[0]],"rating":4}));
    header_command(&mut h, "photo.rate", serde_json::json!({"ids":[ids[1]],"rating":2}));
    header_command(&mut h, "library.select", serde_json::json!({"ids":[ids[1]],"active":ids[1]}));
    let selection = h.app.session.selection.clone();
    for (width, height) in [(1024.0, 680.0), (1024.0, 681.0), (1024.0, 699.0), (1025.0, 800.0), (1239.0, 800.0), (1240.0, 800.0), (1600.0, 800.0)] {
        h.size = vec2(width, height);
        assert!(h.settle(HEADER_TIMEOUT));
        assert!(crate::control::widget_hit(&h.app, "grid:filters").is_some_and(|hit| hit.enabled));
        assert_eq!(h.app.session.catalog.shown_for(ids[1]), ids[0]);
        assert_eq!(h.app.session.visible_cloned().len(), 2);
        assert_eq!(h.app.session.selection, selection);
        assert_pair_marks(&h, ids);
        assert_eq!(h.app.session.catalog.photo(ids[0]).unwrap().rating, 4);
        assert_eq!(h.app.session.catalog.photo(ids[1]).unwrap().rating, 2);
    }
}

#[test]
fn physical_variant_disclosure_is_inspect_only_and_owns_popup_input() {
    use lightcraft_catalog::{Flag, Op};
    use serde_json::json;
    let (mut h, [raw, jpeg, other]) = paired_header_app(false);
    header_command(&mut h, "library.pairs", json!({"on":true}));
    h.app
        .session
        .catalog
        .apply(Op::Batch {
            ops: vec![
                Op::SetFlag { id: raw, flag: Flag::Reject },
                Op::SetRating { id: raw, rating: 4 },
                Op::SetFlag { id: jpeg, flag: Flag::Pick },
                Op::SetRating { id: jpeg, rating: 3 },
            ],
        })
        .unwrap();
    header_command(&mut h, "library.select", json!({"ids":[raw.0],"active":raw.0}));
    let badge = format!("exposureBadgeMixed:{}", raw.0);
    let one = format!("variant:inspect:{}", raw.0);
    let two = format!("variant:inspect:{}", jpeg.0);
    assert!(h.step_until(HEADER_TIMEOUT, |h| crate::control::widget_hit(&h.app, &badge).is_some()));
    h.view.ctx.enable_accesskit();
    let badge_hit = crate::control::widget_hit(&h.app, &badge).unwrap();
    h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Click,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: badge_hit.id.accesskit_id(),
        data: None,
    }));
    h.events.push(egui::Event::Key {
        key: egui::Key::P,
        physical_key: Some(egui::Key::P),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    assert!(h.step_until(HEADER_TIMEOUT, |h| [&one, &two].iter().all(|id| crate::control::widget_hit(&h.app, id).is_some())));
    assert!(h.painted_text().iter().any(|s| s.contains("Picked")));
    assert!(h.painted_text().iter().any(|s| s.contains("Rejected")));
    assert!(!h.app.widgets.iter().any(|(id, _)| id.starts_with("variant:mark:") || id.starts_with("variant:rate:")));
    let marks = |h: &crate::headless::Headless| {
        [raw, jpeg].map(|id| {
            let p = h.app.session.catalog.photo(id).unwrap();
            (p.flag, p.rating)
        })
    };
    let expected = [(Flag::Reject, 4), (Flag::Pick, 3)];
    assert_eq!(marks(&h), expected, "same-batch AX disclosure activation must own the photo shortcut");
    for key in ["P", "X", "5"] {
        assert_eq!(h.request("ui.key", json!({"key":key}), HEADER_TIMEOUT)["ok"], true);
        assert_eq!(marks(&h), expected, "popup must not mark a hidden exposure: {key}");
    }
    // The real host menu policy runs before dialog routing. The generic
    // ui.menu.invoke RPC is not a test of this path.
    for command in ["photo.flag", "photo.rejectStack", "photo.delete", "photo.deletePermanently", "dialog.rename"] {
        let params = json!({"id":raw.0,"flag":"none"});
        assert_eq!(crate::menubar::native_command_policy(&h.app, command), crate::menubar::NativeCommand::Blocked);
        assert!(crate::menubar::run_item(&mut h.app, command, params).is_err());
        assert!(h.app.ui.dialog.is_none());
    }
    assert_eq!(marks(&h), expected);
    // Real command-boundary ABA retires the disclosure even before next paint.
    let old_hit = crate::control::widget_hit(&h.app, &two).unwrap();
    h.app.run("library.select", json!({"ids":[other.0],"active":other.0})).unwrap();
    h.app.run("library.select", json!({"ids":[raw.0],"active":raw.0})).unwrap();
    assert!(h.app.run("photo.flag", json!({"flag":"none"})).is_err(), "closing ownership survives same-batch ABA");
    h.step();
    assert!(crate::control::widget_hit(&h.app, &two).is_none());
    assert_eq!(marks(&h), expected);
    assert_eq!(h.request("ui.clickWidget", json!({"id":badge}), HEADER_TIMEOUT)["ok"], true);
    assert!(h.step_until(HEADER_TIMEOUT, |h| crate::control::widget_hit(&h.app, &two).is_some()));
    let new_hit = crate::control::widget_hit(&h.app, &two).unwrap();
    assert_ne!(old_hit.id, new_hit.id, "a retired opening cannot share native row identity with fresh disclosure");
    h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Click,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: old_hit.id.accesskit_id(),
        data: None,
    }));
    h.events.push(egui::Event::Key {
        key: egui::Key::X,
        physical_key: Some(egui::Key::X),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    assert!(h.app.ui.view.is_grid(), "stale AX row cannot inspect a later opening");
    assert_eq!(marks(&h), expected);

    assert_eq!(h.request("ui.clickWidget", json!({"id":two}), HEADER_TIMEOUT)["ok"], true);
    assert_eq!(h.app.ui.view, crate::state::ViewMode::Detail);
    assert_eq!(h.app.session.active(), Some(jpeg));
    assert_eq!(marks(&h), expected);
    assert!(!h.app.session.visible().contains(&jpeg));
    assert!(h.app.session.catalog.settings().pairs);
}

#[test]
fn variant_badge_held_native_press_owns_shortcuts_until_release() {
    use lightcraft_catalog::{Flag, Op};
    use serde_json::json;
    let (mut h, [raw, jpeg, other]) = paired_header_app(false);
    header_command(&mut h, "library.pairs", json!({"on":true}));
    h.app
        .session
        .catalog
        .apply(Op::Batch { ops: vec![Op::SetFlag { id: raw, flag: Flag::Reject }, Op::SetFlag { id: jpeg, flag: Flag::Pick }] })
        .unwrap();
    header_command(&mut h, "library.select", json!({"ids":[other.0],"active":other.0}));
    let badge = format!("exposureBadgeMixed:{}", raw.0);
    assert!(h.step_until(HEADER_TIMEOUT, |h| crate::control::widget_hit(&h.app, &badge).is_some()));
    let at = crate::control::widget_hit(&h.app, &badge).unwrap().interact_rect.center();
    h.events.push(egui::Event::PointerMoved(at));
    h.step();
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    assert!(h.view.ctx.input(|i| i.pointer.primary_down()));
    assert!(h.app.exposure_disclosure_press.is_some());
    h.events.push(egui::Event::Key {
        key: egui::Key::P,
        physical_key: Some(egui::Key::P),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    assert!(h.view.ctx.input(|i| i.pointer.primary_down()));
    assert_eq!([raw, jpeg, other].map(|id| h.app.session.catalog.photo(id).unwrap().flag), [Flag::Reject, Flag::Pick, Flag::None]);
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.step();
    assert!(h.step_until(HEADER_TIMEOUT, |h| crate::control::widget_hit(&h.app, &format!("variant:inspect:{}", jpeg.0)).is_some()));
    assert!(h.app.exposure_disclosure_press.is_none());
    assert_eq!([raw, jpeg, other].map(|id| h.app.session.catalog.photo(id).unwrap().flag), [Flag::Reject, Flag::Pick, Flag::None]);
}

#[test]
fn held_variant_badge_cannot_reopen_after_filter_route_aba() {
    use lightcraft_catalog::{Flag, Op};
    use serde_json::json;
    let (mut h, [raw, jpeg, other]) = paired_header_app(false);
    header_command(&mut h, "library.pairs", json!({"on":true}));
    h.app
        .session
        .catalog
        .apply(Op::Batch {
            ops: vec![
                Op::SetFlag { id: raw, flag: Flag::Reject },
                Op::SetRating { id: raw, rating: 4 },
                Op::SetFlag { id: jpeg, flag: Flag::Pick },
                Op::SetRating { id: jpeg, rating: 3 },
            ],
        })
        .unwrap();
    header_command(&mut h, "library.filter", json!({"rating":4}));
    header_command(&mut h, "library.select", json!({"ids":[raw.0],"active":raw.0}));
    let badge = format!("exposureBadgeMixed:{}", raw.0);
    let row = format!("variant:inspect:{}", jpeg.0);
    assert!(h.step_until(HEADER_TIMEOUT, |h| crate::control::widget_hit(&h.app, &badge).is_some()));
    let hit = crate::control::widget_hit(&h.app, &badge).unwrap();
    let at = hit.interact_rect.center();
    h.events.push(egui::Event::PointerMoved(at));
    h.step();
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    assert!(h.app.exposure_disclosure_press.is_some());
    let filter = h.app.session.filter.clone();
    h.app.run("library.toggleFilters", json!({})).unwrap();
    assert_ne!(h.app.session.filter, filter);
    h.app.run("library.toggleFilters", json!({})).unwrap();
    assert_eq!(h.app.session.filter, filter);
    h.step();
    assert!(h.app.exposure_disclosure_closing, "route retirement stays owned across held frame");
    assert!(h.app.exposure_disclosure_press.is_some());
    let current = crate::control::widget_hit(&h.app, &badge).unwrap();
    assert_eq!(current.id, hit.id, "same badge native identity survived actual filter ABA");
    assert!(current.interact_rect.contains(at));
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.step();
    h.step();
    assert!(crate::control::widget_hit(&h.app, &row).is_none(), "retired release must not open a fresh popup");
    assert!(h.app.exposure_disclosure.is_none() && !h.app.exposure_disclosure_closing && h.app.exposure_disclosure_press.is_none());
    assert_eq!([raw, jpeg, other].map(|id| h.app.session.catalog.photo(id).unwrap().flag), [Flag::Reject, Flag::Pick, Flag::None]);
    assert_eq!(h.request("ui.clickWidget", json!({"id":badge}), HEADER_TIMEOUT)["ok"], true);
    assert!(h.step_until(HEADER_TIMEOUT, |h| crate::control::widget_hit(&h.app, &row).is_some()));
}

#[test]
fn disclosure_submits_partially_visible_thumb_but_not_hidden_one() {
    use crate::tests_fixtures::SyntheticLibrary;
    let lib = SyntheticLibrary::with_photos("disclosure-partial-thumb", 2);
    let mut app = lib.app();
    let ids: Vec<_> = app.session.catalog.photos().map(|p| p.id).collect();
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    crate::theme::apply(&ctx);
    let draw = |app: &mut LightcraftApp, id, height: f32, time: f64| {
        let mut clip = Rect::NOTHING;
        let mut raw = HeadlessView::raw_input(vec2(480.0, 200.0), 1.0, time, vec![]);
        app.install_framework(&ctx);
        app.raw_input_hook(&ctx, &mut raw);
        let mut out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                clip = ui.clip_rect().intersect(Rect::from_min_size(ui.available_rect_before_wrap().min, vec2(400.0, height)));
                ui.set_clip_rect(clip);
                super::disclosure_row(app, ui, ids[0], id);
            });
        });
        out.textures_delta.clear();
        (clip, crate::widgets::take_registry(&ctx))
    };
    let built = app.renderer.thumb_jobs_built;
    let _ = draw(&mut app, ids[1], 0.0, 0.0);
    assert_eq!(app.renderer.thumb_jobs_built, built, "fully concealed row must not request pixels");
    let _ = draw(&mut app, ids[0], 45.0, 1.0 / 60.0);
    assert_eq!(app.renderer.thumb_jobs_built, built + 1, "45 of 57 points visible is a real preview demand");
    let until = std::time::Instant::now() + HEADER_TIMEOUT;
    loop {
        app.renderer.poll(&ctx, &mut app.session);
        if app.renderer.thumb_of_current(app.session.catalog.photo(ids[0]).unwrap()).is_some() {
            break;
        }
        assert!(std::time::Instant::now() < until, "authored thumbnail never arrived");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let (clip, widgets) = draw(&mut app, ids[0], 45.0, 2.0 / 60.0);
    let name = format!("variant:thumbnail:{}", ids[0].0);
    let shown = widgets.iter().find(|(id, _)| id == &name).unwrap().1;
    assert!(shown.is_positive() && clip.contains_rect(shown) && shown.height() <= 45.0);
}

#[test]
fn mixed_original_mark_refusal_is_visible_for_keyboard_pointer_and_native_menu() {
    use lightcraft_catalog::Flag;
    use serde_json::json;
    let (mut h, [raw, jpeg, other]) = paired_header_app(false);
    header_command(&mut h, "library.pairs", json!({"on":true}));
    header_command(&mut h, "library.select", json!({"ids":[raw.0],"active":raw.0}));
    h.app.ui.auto_advance = true;
    let undo = h.app.session.undo.len();
    let commits = h.app.session.commits();
    let marks = |h: &crate::headless::Headless| {
        [raw, jpeg, other].map(|id| {
            let p = h.app.session.catalog.photo(id).unwrap();
            (p.flag, p.rating, p.label)
        })
    };
    let before = marks(&h);
    for route in ["keyboard", "pointer", "native-menu"] {
        if route == "pointer" {
            header_command(&mut h, "view.detail", json!({}));
        }
        h.app.ui.toast = None;
        match route {
            "keyboard" => assert_eq!(h.request("ui.key", json!({"key":"P"}), HEADER_TIMEOUT)["ok"], true),
            "pointer" => assert_eq!(h.request("ui.clickWidget", json!({"id":"flag:pick"}), HEADER_TIMEOUT)["ok"], true),
            _ => assert_eq!(crate::menubar::run_native_command(&mut h.app, "photo.rate", json!({"rating":5})), crate::menubar::NativeCommand::Run),
        }
        h.step();
        assert!(
            h.app.ui.toast.as_ref().is_some_and(|(text, _, _)| text.contains("Different original decisions") && text.contains("Exposure files")),
            "{route}: {:?}",
            h.app.ui.toast
        );
        assert!(h.painted_text().iter().any(|text| text.contains("Different original decisions")), "{route} must visibly paint the refusal");
        assert_eq!(marks(&h), before, "{route}");
        assert_eq!(h.app.session.active(), Some(raw));
        assert_eq!(h.app.session.undo.len(), undo);
        assert_eq!(h.app.session.commits(), commits);
    }
    let error = h.app.run_typed("photo.flag", json!({"flag":"none"})).unwrap_err();
    assert_eq!(error.kind, lightcraft_engine::ErrorKind::MixedOriginalDecisions);
    // Ordinary unrelated errors remain quiet and cannot be confused with this refusal.
    h.app.ui.toast = None;
    assert!(h.app.run("photo.rate", json!({"rating":99})).is_err());
    assert!(h.app.ui.toast.is_none());
    assert_eq!(marks(&h), before);
    header_command(&mut h, "library.pairs", json!({"on":false}));
    h.app.ui.auto_advance = false;
    header_command(&mut h, "photo.pick", json!({}));
    assert_eq!(marks(&h)[0].0, Flag::Pick);
    assert_eq!(marks(&h)[1], before[1]);
    assert_eq!(marks(&h)[2], before[2]);
    assert!(h.app.ui.toast.as_ref().is_some_and(|(text, _, _)| !text.contains("Different original decisions")));
}
