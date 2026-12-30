//! Deferred Rust regressions: real SDK controls, pointer events, real naming command; no inference.
use super::*;
use crate::headless::HeadlessView;
use crate::widgets::{WidgetHit, take_registries};

#[derive(Clone, Copy)]
enum Pass {
    Real,
    EguiSizing,
    SdkSizing,
}

struct Panel {
    app: LightcraftApp,
    view: HeadlessView,
    list: Unnamed,
    now: f64,
    rects: Vec<(String, Rect)>,
    hits: Vec<(String, WidgetHit)>,
    elements: Vec<craft::ui::runtime::inspect::Element>,
}

impl Panel {
    fn new() -> Self {
        let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), crate::Services::default());
        let photo = app.session.catalog.photos().next().unwrap().id;
        let mut meta = app.session.catalog.photo(photo).unwrap().meta.clone();
        meta.regions = (0..3)
            .map(|i| lightcraft_meta::Region {
                rect: lightcraft_geom::Rect { x0: 0.1 + f64::from(i) * 0.2, y0: 0.2, x1: 0.25 + f64::from(i) * 0.2, y1: 0.5 },
                kind: lightcraft_meta::RegionKind::Face,
                name: None,
                description: None,
            })
            .collect();
        app.session.commit("unnamed port fixture", lightcraft_catalog::Op::SetMeta { id: photo, meta: Box::new(meta) }).unwrap();
        let list = Unnamed {
            total: 3,
            ready: true,
            ordered: true,
            ordering: false,
            lease: Some(app.session.face_mutation_lease()),
            display_epoch: 1,
            faces: (0..3)
                .map(|index| UnnamedFace {
                    photo: photo.0,
                    index,
                    view: lightcraft_geom::Rect { x0: 0.1, y0: 0.2, x1: 0.25, y1: 0.5 },
                    suggestion: None,
                    expected_region: Some(serde_json::to_value(&app.session.catalog.photo(photo).unwrap().meta.regions[index]).unwrap()),
                    expected_revision: Some(app.session.catalog.revision),
                })
                .collect(),
        };
        app.caches.unnamed = Some((Asked::now(&mut app, 0.0), Arc::new(list.clone())));
        let view = HeadlessView::new();
        app.install_framework(&view.ctx);
        Self { app, view, list, now: 0.0, rects: vec![], hits: vec![], elements: vec![] }
    }

    fn frame(&mut self, events: Vec<egui::Event>, pass: Pass) {
        self.now += 1.0 / 60.0;
        let raw = HeadlessView::raw_input(vec2(1200.0, 480.0), 1.0, self.now, events);
        let app = &mut self.app;
        let list = &self.list;
        let mut elements = vec![];
        self.view.run(raw, |ui| {
            let mut draw = |ui: &mut egui::Ui| {
                let (_, record) = craft::ui::runtime::inspect::record(ui, egui::Id::unique("unnamed-port-record"), |ui| {
                    section_header(app, ui, list, pos2(24.0, 48.0), 1150.0);
                    ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(24.0, 160.0), pos2(1150.0, 300.0))), |ui| {
                        naming_bar(app, ui);
                    });
                });
                if let Some(record) = record {
                    elements = record.elements.clone();
                }
            };
            match pass {
                Pass::Real => draw(ui),
                Pass::EguiSizing => {
                    ui.scope_builder(egui::UiBuilder::new().sizing_pass(), |ui| draw(ui));
                }
                Pass::SdkSizing => {
                    craft::ui::runtime::measure::run(&ui.ctx().clone(), || draw(ui));
                }
            }
        });
        (self.rects, self.hits) = take_registries(&self.view.ctx);
        self.elements = elements;
    }

    fn target(&self, id: &str) -> Rect {
        let rect = self.rects.iter().find(|(key, _)| key == id).unwrap().1;
        let hit = self.hits.iter().find(|(key, _)| key == id).unwrap().1;
        let element = self
            .elements
            .iter()
            .find(|element| element.id == hit.id && element.part.is_none())
            .expect("automation points at the real SDK component, not a probe");
        assert_eq!(element.component, "Button");
        assert_eq!(element.rect, rect);
        assert_eq!(hit.interact_rect, rect.intersect(hit.interact_rect));
        rect
    }

    fn click(&mut self, id: &str) {
        let pos = self.target(id).center();
        self.frame(vec![egui::Event::PointerMoved(pos)], Pass::Real);
        for pressed in [true, false] {
            self.frame(
                vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }],
                Pass::Real,
            );
        }
        self.frame(vec![], Pass::Real);
    }

    fn keys(&self) -> std::collections::HashSet<(u64, usize)> {
        self.list.faces.iter().map(|face| (face.photo, face.index)).collect()
    }
}

#[test]
fn unnamed_port_select_all_none_and_clear_keep_exact_face_keys_and_never_name() {
    let mut p = Panel::new();
    let undo = p.app.session.undo.len();
    p.app.ui.unnamed_selected.insert((p.list.faces[0].photo, 1));
    p.app.ui.unnamed_anchor = Some(1);
    p.frame(vec![], Pass::Real);
    p.frame(vec![], Pass::Real);
    p.click("unnamed:selectAll");
    assert_eq!(p.app.ui.unnamed_selected, p.keys());
    assert!(p.view.painted_text().iter().any(|text| text == "Select none"));
    p.click("unnamed:selectAll");
    assert!(p.app.ui.unnamed_selected.is_empty());
    assert_eq!(p.app.ui.unnamed_anchor, Some(1), "select-none preserves the existing range anchor");
    p.click("unnamed:selectAll");
    p.app.ui.unnamed_name = "Not submitted".into();
    p.click("unnamed:clear");
    assert!(p.app.ui.unnamed_selected.is_empty());
    assert!(p.app.ui.unnamed_name.is_empty());
    assert_eq!(p.app.ui.unnamed_anchor, None);
    assert_eq!(p.app.session.undo.len(), undo);
    let photo = lightcraft_catalog::PhotoId(p.list.faces[0].photo);
    assert!(p.app.session.catalog.photo(photo).unwrap().meta.regions.iter().all(|region| region.name.is_none()));
}

#[test]
fn unnamed_port_select_all_then_type_and_return_names_exact_keys_in_one_undo() {
    let mut p = Panel::new();
    p.frame(vec![], Pass::Real);
    p.frame(vec![], Pass::Real);
    p.click("unnamed:selectAll");
    assert_eq!(p.app.ui.unnamed_selected, p.keys());
    let undo = p.app.session.undo.len();
    p.frame(vec![egui::Event::Text("Port Example".into())], Pass::Real);
    for pressed in [true, false] {
        p.frame(
            vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE }],
            Pass::Real,
        );
    }
    let photo = lightcraft_catalog::PhotoId(p.list.faces[0].photo);
    assert!(p.app.session.catalog.photo(photo).unwrap().meta.regions.iter().all(|region| region.name.as_deref() == Some("Port Example")));
    assert_eq!(p.app.session.undo.len(), undo + 1);
    assert!(p.app.ui.unnamed_selected.is_empty() && p.app.ui.unnamed_name.is_empty());
    assert_eq!(p.app.ui.unnamed_anchor, None);
}

#[test]
fn unnamed_port_open_settings_only_when_detection_is_off_and_list_is_empty() {
    let mut p = Panel::new();
    p.view.ctx.enable_accesskit();
    p.list = Unnamed::default();
    p.frame(vec![], Pass::Real);
    p.frame(vec![], Pass::Real);
    p.click("unnamed:openSettings");
    assert_eq!(p.app.ui.dialog, Some(crate::state::Dialog::Settings { tab: "models".into() }));
    p.app.ui.dialog = None;
    let face = UnnamedFace {
        photo: 17,
        index: 3,
        view: lightcraft_geom::Rect { x0: 0.1, y0: 0.2, x1: 0.3, y1: 0.4 },
        suggestion: None,
        expected_region: None,
        expected_revision: None,
    };
    p.list.faces.push(face);
    p.list.ordered = false;
    p.frame(vec![], Pass::Real);
    p.target("unnamed:selectAll");
    assert!(!p.rects.iter().any(|(id, _)| id == "unnamed:openSettings"));
    let text = p.view.painted_text().join(" ");
    assert!(text.contains("Select faces to name"));
    assert!(!text.contains("Click faces to select them"));
    let tree = p.view.accesskit.as_ref().unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == egui::accesskit::Role::Label
            && node.value() == Some("Select faces to name")
            && node.description().is_some_and(|description| description.contains("Click faces to select them"))
    }));
    p.list.faces.clear();
    p.list.ready = true;
    for pending in [7, 0] {
        p.app.caches.faces_pending = pending;
        p.frame(vec![], Pass::Real);
        assert!(!p.rects.iter().any(|(id, _)| id == "unnamed:openSettings" || id == "unnamed:selectAll"));
        let text = p.view.painted_text().join(" ");
        assert!(text.contains(if pending > 0 { "Looking through your photos" } else { "No unnamed faces" }), "{text}");
    }
}

#[test]
fn until_the_first_order_is_ready_the_section_says_so_and_offers_nothing_to_select() {
    let mut p = Panel::new();
    p.view.ctx.enable_accesskit();
    p.list.ordered = false;
    p.list.ordering = true;
    p.frame(vec![], Pass::Real);
    assert!(p.view.painted_text().join(" ").contains("Putting the faces in order"));
    assert!(!p.rects.iter().any(|(id, _)| id == "unnamed:selectAll"));
    // a newer order being worked out leaves the last one on screen
    p.list.ordered = true;
    p.frame(vec![], Pass::Real);
    let text = p.view.painted_text().join(" ");
    assert!(text.contains("Similar faces grouped · Select to name"));
    assert!(!text.contains("Faces that look alike are next to each other"));
    let tree = p.view.accesskit.as_ref().unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == egui::accesskit::Role::Label
            && node.value() == Some("Similar faces grouped · Select to name")
            && node.description().is_some_and(|description| description.contains("Faces that look alike are next to each other"))
    }));
    p.target("unnamed:selectAll");
}

#[test]
fn unnamed_port_sizing_never_registers_or_changes_selection_or_settings() {
    for pass in [Pass::EguiSizing, Pass::SdkSizing] {
        for target in ["unnamed:selectAll", "unnamed:clear", "unnamed:openSettings"] {
            let mut p = Panel::new();
            if target == "unnamed:openSettings" {
                p.list = Unnamed::default();
            } else {
                p.app.ui.unnamed_selected.insert((p.list.faces[0].photo, 1));
                p.app.ui.unnamed_name = "Keep draft".into();
                p.app.ui.unnamed_anchor = Some(1);
            }
            p.frame(vec![], Pass::Real);
            p.frame(vec![], Pass::Real);
            let pos = p.target(target).center();
            let before = (
                p.app.ui.unnamed_selected.clone(),
                p.app.ui.unnamed_name.clone(),
                p.app.ui.unnamed_anchor,
                p.app.ui.dialog.clone(),
                p.app.session.undo.len(),
            );
            p.frame(vec![egui::Event::PointerMoved(pos)], pass);
            for pressed in [true, false] {
                p.frame(
                    vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }],
                    pass,
                );
                assert!(!p.rects.iter().any(|(id, _)| id == target));
                assert!(!p.hits.iter().any(|(id, _)| id == target));
            }
            let after = (
                p.app.ui.unnamed_selected.clone(),
                p.app.ui.unnamed_name.clone(),
                p.app.ui.unnamed_anchor,
                p.app.ui.dialog.clone(),
                p.app.session.undo.len(),
            );
            assert_eq!(before, after);
        }
    }
}

#[test]
fn unnamed_port_stale_display_after_identical_undo_cannot_name() {
    let mut p = Panel::new();
    p.frame(vec![], Pass::Real);
    p.frame(vec![], Pass::Real);
    p.click("unnamed:selectAll");
    let photo = lightcraft_catalog::PhotoId(p.list.faces[0].photo);
    // Slot and metadata return to their previous values, but the display receipt
    // predates the remove/undo. The old selection cannot authorize a name.
    p.app.session.execute("photo.removeRegion", &json!({"id":photo.0,"index":0})).unwrap();
    p.app.session.execute("edit.undo", &json!({})).unwrap();
    let undo = p.app.session.undo.len();
    p.frame(vec![egui::Event::Text("Wrong".into())], Pass::Real);
    for pressed in [true, false] {
        p.frame(
            vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE }],
            Pass::Real,
        );
    }
    assert!(p.app.session.catalog.photo(photo).unwrap().meta.regions.iter().all(|r| r.name.is_none()));
    assert_eq!(p.app.session.undo.len(), undo);
}

#[test]
fn unnamed_port_old_display_after_other_library_reuses_ids_cannot_name() {
    let mut p = Panel::new();
    p.frame(vec![], Pass::Real);
    p.frame(vec![], Pass::Real);
    p.click("unnamed:selectAll");
    let photo = lightcraft_catalog::PhotoId(p.list.faces[0].photo);
    let mut other = Panel::new();
    assert_eq!(other.list.faces[0].photo, photo.0);
    assert_eq!(p.app.session.catalog.revision, other.app.session.catalog.revision);
    assert_eq!(p.app.session.catalog.photo(photo).unwrap().meta.regions, other.app.session.catalog.photo(photo).unwrap().meta.regions);
    // Simulate the interval before the next library-changed frame: old UI
    // data is still present, but the session is already a new owner.
    std::mem::swap(&mut p.app.session, &mut other.app.session);
    let undo = p.app.session.undo.len();
    p.frame(vec![egui::Event::Text("Wrong".into())], Pass::Real);
    for pressed in [true, false] {
        p.frame(
            vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE }],
            Pass::Real,
        );
    }
    assert!(p.app.session.catalog.photo(photo).unwrap().meta.regions.iter().all(|r| r.name.is_none()));
    assert_eq!(p.app.session.undo.len(), undo);
}

#[test]
fn held_naming_bar_press_cannot_retarget_after_selection_aba() {
    let mut p = Panel::new();
    // Select one actual displayed row using the same tile-selection handler.
    super::click(&mut p.app, &p.list, 0, false);
    p.app.ui.unnamed_name = "Wrong".into();
    p.frame(vec![], Pass::Real);
    p.frame(vec![], Pass::Real);
    let old_name = p.hits.iter().find(|(k, _)| k == "unnamed:name").unwrap().1.id;
    let old_field = p.hits.iter().find(|(k, _)| k == "field:unnamedName").unwrap().1.id;
    let pos = p.target("unnamed:name").center();
    p.frame(vec![egui::Event::PointerMoved(pos)], Pass::Real);
    p.frame(
        vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }],
        Pass::Real,
    );

    // Same selected keys at release, but a different user selection instance.
    // Exercise the same handlers as a real tile activation, independent of
    // gesture routing details while the original mouse press remains held.
    super::click(&mut p.app, &p.list, 0, false);
    super::click(&mut p.app, &p.list, 1, false);
    super::click(&mut p.app, &p.list, 1, false);
    super::click(&mut p.app, &p.list, 0, false);
    p.frame(vec![], Pass::Real);
    assert_ne!(p.hits.iter().find(|(k, _)| k == "unnamed:name").unwrap().1.id, old_name);
    assert_ne!(p.hits.iter().find(|(k, _)| k == "field:unnamedName").unwrap().1.id, old_field);
    assert!(p.target("unnamed:name").contains(pos), "same visible control location");
    let undo = p.app.session.undo.len();
    p.frame(
        vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }],
        Pass::Real,
    );
    let photo = lightcraft_catalog::PhotoId(p.list.faces[0].photo);
    assert_eq!(p.app.session.undo.len(), undo);
    assert!(p.app.session.catalog.photo(photo).unwrap().meta.regions.iter().all(|r| r.name.is_none()));

    // A genuinely fresh activation still names precisely the selected face.
    p.click("unnamed:name");
    let regions = &p.app.session.catalog.photo(photo).unwrap().meta.regions;
    assert_eq!(regions[0].name.as_deref(), Some("Wrong"));
    assert!(regions[1..].iter().all(|r| r.name.is_none()));
    assert_eq!(p.app.session.undo.len(), undo + 1);
}

#[test]
fn measuring_naming_bar_cannot_consume_focus_or_clear_empty_draft() {
    for pass in [Pass::EguiSizing, Pass::SdkSizing] {
        let mut p = Panel::new();
        p.app.ui.unnamed_name = "draft".into();
        p.app.ui.unnamed_focus = true;
        p.frame(vec![], pass);
        assert_eq!(p.app.ui.unnamed_name, "draft");
        assert!(p.app.ui.unnamed_focus);
        super::click(&mut p.app, &p.list, 0, false);
        p.frame(
            vec![
                egui::Event::Text("not real".into()),
                egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE },
            ],
            pass,
        );
        assert_eq!(p.app.ui.unnamed_name, "draft");
        assert!(p.app.ui.unnamed_focus, "measurement must not consume pending focus");
        assert_eq!(p.app.ui.unnamed_selected.len(), 1);
        let photo = lightcraft_catalog::PhotoId(p.list.faces[0].photo);
        assert!(p.app.session.catalog.photo(photo).unwrap().meta.regions.iter().all(|r| r.name.is_none()));
    }
}

#[test]
fn held_autocomplete_press_cannot_name_the_reselected_row() {
    let mut p = Panel::new();
    let photo = lightcraft_catalog::PhotoId(p.list.faces[0].photo);
    p.app.session.execute("faces.setName", &json!({"id":photo.0,"index":2,"name":"Port Ann"})).unwrap();
    p.list.faces.pop();
    p.list.total = 2;
    p.list.display_epoch += 1;
    for f in &mut p.list.faces {
        f.expected_revision = Some(p.app.session.catalog.revision);
    }
    let asked = Asked::now(&mut p.app, 0.0);
    p.app.caches.unnamed = Some((asked, Arc::new(p.list.clone())));
    super::click(&mut p.app, &p.list, 0, false);
    p.app.ui.unnamed_name = "Port".into();
    p.frame(vec![], Pass::Real);
    p.frame(vec![], Pass::Real);
    let key = "unnamed:pick:Port Ann";
    let old = p.hits.iter().find(|(k, _)| k == key).unwrap().1.id;
    let pos = p.target(key).center();
    p.frame(vec![egui::Event::PointerMoved(pos)], Pass::Real);
    p.frame(
        vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }],
        Pass::Real,
    );
    super::click(&mut p.app, &p.list, 0, false);
    super::click(&mut p.app, &p.list, 1, false);
    p.frame(vec![], Pass::Real);
    assert_ne!(old, p.hits.iter().find(|(k, _)| k == key).unwrap().1.id);
    assert!(p.target(key).contains(pos));
    let undo = p.app.session.undo.len();
    p.frame(
        vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }],
        Pass::Real,
    );
    assert_eq!(p.app.session.undo.len(), undo);
    assert!(p.app.session.catalog.photo(photo).unwrap().meta.regions[..2].iter().all(|r| r.name.is_none()));
    p.click(key);
    let regions = &p.app.session.catalog.photo(photo).unwrap().meta.regions;
    assert!(regions[0].name.is_none());
    assert_eq!(regions[1].name.as_deref(), Some("Port Ann"));
    assert_eq!(regions[2].name.as_deref(), Some("Port Ann"));
    assert_eq!(p.app.session.undo.len(), undo + 1);
}

#[test]
fn held_naming_press_cannot_survive_actual_ui_state_replacement_or_view_round_trip() {
    for replace_state in [true, false] {
        let mut p = Panel::new();
        p.app.ui.view = crate::state::ViewMode::People;
        super::click(&mut p.app, &p.list, 0, false);
        p.app.ui.unnamed_name = "Wrong".into();
        p.frame(vec![], Pass::Real);
        p.frame(vec![], Pass::Real);
        let old = p.hits.iter().find(|(k, _)| k == "unnamed:name").unwrap().1.id;
        let pos = p.target("unnamed:name").center();
        p.frame(vec![egui::Event::PointerMoved(pos)], Pass::Real);
        p.frame(
            vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }],
            Pass::Real,
        );
        if replace_state {
            let (req, _rx) = crate::control::ControlRequest::new("ui.set", json!({"view":"people"}));
            match crate::control::handle(&mut p.app, &p.view.ctx, &req) {
                crate::control::Outcome::Done(v) => assert_eq!(v["ok"], true, "{v}"),
                _ => panic!("ui.set must finish synchronously"),
            }
        } else {
            p.app.run("view.person", json!({"name":"Test"})).unwrap();
            p.app.run("view.people", json!({})).unwrap();
        }
        // The old selection is retired; explicitly select the same displayed
        // key again, using the actual refreshed list after route churn.
        assert!(p.app.ui.unnamed_selected.is_empty());
        p.list = (*super::faces(&mut p.app, p.now, true)).clone();
        super::click(&mut p.app, &p.list, 0, false);
        p.app.ui.unnamed_name = "Wrong".into();
        p.frame(vec![], Pass::Real);
        assert_ne!(p.hits.iter().find(|(k, _)| k == "unnamed:name").unwrap().1.id, old);
        assert!(p.target("unnamed:name").contains(pos));
        let undo = p.app.session.undo.len();
        p.frame(
            vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }],
            Pass::Real,
        );
        let photo = lightcraft_catalog::PhotoId(p.list.faces[0].photo);
        assert_eq!(p.app.session.undo.len(), undo);
        assert!(p.app.session.catalog.photo(photo).unwrap().meta.regions.iter().all(|r| r.name.is_none()));
        p.click("unnamed:name");
        assert_eq!(p.app.session.catalog.photo(photo).unwrap().meta.regions[0].name.as_deref(), Some("Wrong"));
    }
}
