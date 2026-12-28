//! Reviewed catalog-only relink of a bounded exact missing-path group.

use crate::{
    LightcraftApp,
    i18n::tr,
    pick::{PickRequest, Picked},
    state::Dialog,
};
use lightcraft_catalog::PhotoId;
use serde_json::{Value, json};

/// Pin the actual record and old path before opening the asynchronous native picker.
pub(crate) fn choose(app: &mut LightcraftApp, params: &Value) -> Result<Value, String> {
    if cfg!(target_arch = "wasm32") {
        return Err(tr("Shared missing-file review requires a native filesystem.").into());
    }
    if app.ui.dialog.is_some() {
        return Err(tr("Close the current review or dialog first.").into());
    }
    let id = match params.get("id") {
        None | Some(Value::Null) => app.session.active().ok_or_else(|| tr("Select a missing photo first.").to_string())?,
        Some(v) => PhotoId(v.as_u64().ok_or_else(|| tr("Select a valid photo.").to_string())?),
    };
    let old =
        app.session.catalog.photo(id).and_then(|p| p.library_file()).ok_or_else(|| tr("This record has no library file.").to_string())?.to_owned();
    if params.get("oldPath").is_some_and(|v| v.as_str() != Some(old.as_str())) {
        return Err(tr("The record's path changed while choosing the file. Start a fresh review.").into());
    }
    let path = match params.get("path").and_then(Value::as_str) {
        Some(path) => Some(path.to_owned()),
        None => {
            if crate::pick::pending_for_another_photo(app, "photo.locateGroup", id.0) {
                return Err(tr("Close the file picker for the other photo first.").into());
            }
            let request = PickRequest::file(tr("Choose Replacement File…"), tr("Photos"), lightcraft_engine::import::EXTENSIONS);
            match crate::pick::ask(app, "photo.locateGroup", &json!({"id":id.0,"oldPath":old}), "path", request, |s| {
                s.pick_files.as_mut().map(|f| f())
            }) {
                Picked::Now(paths) => paths.into_iter().next(),
                Picked::Later => None,
                Picked::Unavailable => return Err(tr("No native file picker is available.").into()),
                Picked::Failed(e) => return Err(e),
            }
        }
    };
    let Some(path) = path else { return Ok(Value::Null) };
    let mut review = app.run("library.previewRelinkGroup", json!({"oldPath":old,"path":path}))?;
    // The engine's token scopes the entire bounded same-path group. Preserve
    // the user's exact initiating record separately for presentation only;
    // never borrow a different active/selected record's render.
    if !rows(&review).any(|row| row["id"].as_u64() == Some(id.0) && row["oldPath"].as_str() == Some(old.as_str())) {
        return Err(tr("The requested record is not in the current reviewed group. Start a fresh review.").into());
    }
    review["reviewedId"] = json!(id.0);
    app.ui.dialog = Some(Dialog::RelinkGroup { library: app.session.library_generation(), review, selected: Vec::new(), error: None });
    Ok(Value::Null)
}

fn rows(review: &Value) -> impl Iterator<Item = &Value> {
    review["records"].as_array().into_iter().flatten()
}

pub(crate) fn can_apply(app: &LightcraftApp, dialog: &Dialog) -> bool {
    let Dialog::RelinkGroup { library, review, selected, error } = dialog else { return false };
    *library == app.session.library_generation()
        && error.is_none()
        && !selected.is_empty()
        && selected.iter().all(|id| {
            rows(review)
                .any(|r| r["id"].as_u64() == Some(*id) && r["xmpPending"].is_null() && app.session.catalog.xmp_pending(PhotoId(*id)).is_none())
        })
}

pub(crate) fn apply(app: &mut LightcraftApp, dialog: &Dialog) -> Result<Value, String> {
    if !can_apply(app, dialog) {
        return Err(tr("Select eligible records from a current review.").into());
    }
    let Dialog::RelinkGroup { review, selected, .. } = dialog else { return Err(tr("No review is open.").into()) };
    app.run("library.applyRelinkGroup", json!({"plan":review["plan"],"ids":selected,"confirm":true}))
}

/// The only available old-side picture is an already resident, rendered
/// thumbnail of the exact initiating record and current Photo allocation.
/// No preview request, source read, candidate graph or identity test here.
pub(crate) fn cached_reviewed_thumb<'a>(app: &'a LightcraftApp, library: u64, review: &Value) -> Option<&'a crate::render::Tex> {
    if library != app.session.library_generation() || review["identityVerified"] != false {
        return None;
    }
    let id = PhotoId(review["reviewedId"].as_u64()?);
    let old = review["oldPath"].as_str()?;
    if !rows(review).any(|row| row["id"].as_u64() == Some(id.0) && row["oldPath"].as_str() == Some(old)) {
        return None;
    }
    let photo = app.session.catalog.photo(id)?;
    if photo.library_file() != Some(old) {
        return None;
    }
    app.renderer.thumb_of_current(photo).filter(|tex| tex.photo == id && tex.size[0] > 0 && tex.size[1] > 0)
}

fn real(ui: &egui::Ui) -> bool {
    !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx())
}

fn remaining(ui: &egui::Ui, top: f32, body_max: f32) -> f32 {
    (body_max - (ui.cursor().top() - top)).min(ui.clip_rect().bottom() - ui.cursor().top()).max(1.0)
}

/// The selected reference is the 1440×900 foreground. Smaller screens and
/// RTL hosts keep the established compact/translated modal treatment.
pub(crate) fn reference_wide(ui: &egui::Ui) -> bool {
    let screen = ui.ctx().content_rect();
    screen.width() >= 1380.0 && screen.height() >= 880.0 && !craft::ui::runtime::env::Env::of(ui).direction.is_rtl()
}

fn normal_paper(ctx: &egui::Context) -> bool {
    crate::theme::current(ctx) == Some(crate::theme::ThemeKind::Paper)
        && !craft::ui::style::StyleCx::with_root(ctx, |cx| cx.contrast() == craft::theme::Contrast::High)
}

fn card_frame(ui: &egui::Ui, margin: egui::Margin, reference: bool) -> egui::Frame {
    let p = crate::theme::ShellPalette::current(ui.ctx());
    let fill = if reference && normal_paper(ui.ctx()) { egui::Color32::WHITE } else { p.field };
    egui::Frame::NONE.fill(fill).stroke(egui::Stroke::new(1.0, p.divider)).corner_radius(8.0).inner_margin(margin)
}

struct PathCard<'a> {
    heading: &'static str,
    widget: &'static str,
    path: &'a str,
    record: Option<u64>,
    records: usize,
    thumbnail: Option<&'a crate::render::Tex>,
    candidate: bool,
}

fn path_facts(ui: &mut egui::Ui, card: &PathCard<'_>, displayed: bool) {
    let p = crate::theme::ShellPalette::current(ui.ctx());
    let file = std::path::Path::new(card.path).file_name().and_then(|name| name.to_str()).unwrap_or(card.path);
    ui.label(egui::RichText::new(if file.is_empty() { tr("Path unavailable") } else { file }).size(17.0).strong().color(p.text));
    // The exact reviewed path stays selectable even when a long path wraps
    // inside the independently scrollable comparison pane.
    ui.add(egui::Label::new(egui::RichText::new(card.path).color(p.muted)).wrap().selectable(true));
    if card.candidate {
        ui.label(tr("Regular file at review time"));
        ui.label(tr("Candidate image not inspected"));
    } else {
        if let Some(id) = card.record {
            ui.small(format!("{} #{id}", tr("Requested record")));
        }
        ui.small(format!("{} {}", card.records, tr("records at reviewed path")));
        ui.label(tr(if displayed {
            "Cached catalog render; may include edits"
        } else if card.thumbnail.is_some() {
            "Cached render available in a wider review"
        } else {
            "No resident catalog render"
        }));
    }
}

fn preview_matte(ui: &mut egui::Ui, tex: Option<&crate::render::Tex>, size: egui::Vec2, widget: &str) {
    let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let palette = crate::theme::ShellPalette::current(ui.ctx());
    ui.painter().rect_filled(area, 2.0, palette.control);
    if real(ui) {
        crate::widgets::register_geometry(ui.ctx(), widget, area.intersect(ui.clip_rect()));
    }
    if let Some(tex) = tex {
        let fit = crate::panels::detail::fit_texture_rect(area, tex.size);
        ui.painter().with_clip_rect(area).image(
            tex.id(),
            fit,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
}

fn path_card(ui: &mut egui::Ui, card: PathCard<'_>, preview_height: f32, reference: bool, card_height: f32) {
    let margin = if reference {
        20
    } else if preview_height > 0.0 {
        16
    } else {
        8
    };
    let card_ui = card_frame(ui, egui::Margin::same(margin), reference).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        let inner_top = ui.cursor().top();
        if reference {
            ui.set_min_height((card_height - 2.0 * f32::from(margin)).max(0.0));
            let palette = crate::theme::ShellPalette::current(ui.ctx());
            ui.label(egui::RichText::new(tr(card.heading)).size(15.0).strong().color(palette.muted));
            ui.add_space((inner_top + 40.0 - ui.cursor().top()).max(0.0));
        } else {
            ui.strong(tr(card.heading));
        }
        if preview_height > 0.0 && ui.available_width() >= 350.0 {
            let width = (ui.available_width() * 0.48).clamp(100.0, 306.0);
            ui.horizontal(|ui| {
                if reference {
                    ui.spacing_mut().item_spacing.x = 24.0;
                }
                // A neutral empty matte when unavailable. Never paint a
                // look-alike candidate or borrow a different record's image.
                let widget = if card.candidate { "repair:candidatePreview" } else { "repair:oldPreview" };
                preview_matte(ui, card.thumbnail, egui::vec2(width, preview_height), widget);
                ui.vertical(|ui| {
                    ui.set_max_width(ui.available_width());
                    path_facts(ui, &card, card.thumbnail.is_some());
                });
            });
        } else {
            path_facts(ui, &card, false);
        }
        if reference {
            // Both statements describe the explicit review, not a new file
            // inspection, content identity or a promise about later changes.
            ui.add_space((inner_top + card_height - 88.0 - ui.cursor().top()).max(0.0));
            let palette = crate::theme::ShellPalette::current(ui.ctx());
            ui.label(
                egui::RichText::new(tr(if card.candidate { "Candidate path differs." } else { "Old link was unresolved at review time." }))
                    .size(14.0)
                    .color(palette.muted),
            );
        }
    });
    if real(ui) {
        crate::widgets::register_geometry(ui.ctx(), card.widget, card_ui.response.rect.intersect(ui.clip_rect()));
    }
}

#[derive(Clone, Copy)]
struct ComparisonLayout {
    wide: bool,
    height: f32,
    reference: bool,
}

fn comparison(app: &LightcraftApp, ui: &mut egui::Ui, library: u64, review: &Value, layout: ComparisonLayout, error: Option<&str>) {
    let ComparisonLayout { wide, height, reference } = layout;
    let preview_height = if wide { (height - 64.0).clamp(80.0, 245.0) } else { 0.0 };
    let cards = [
        PathCard {
            heading: "01 / Catalog record",
            widget: "repair:oldCard",
            path: review["oldPath"].as_str().unwrap_or_default(),
            record: review["reviewedId"].as_u64(),
            records: rows(review).count(),
            thumbnail: cached_reviewed_thumb(app, library, review),
            candidate: false,
        },
        PathCard {
            heading: "02 / Candidate file",
            widget: "repair:candidateCard",
            path: review["path"].as_str().unwrap_or_default(),
            record: None,
            records: 0,
            thumbnail: None,
            candidate: true,
        },
    ];
    let scroll =
        egui::ScrollArea::vertical().id_salt("relinkGroupComparison").max_height(height).min_scrolled_height(0.0).auto_shrink([false, false]).show(
            ui,
            |ui| {
                if let Some(error) = error {
                    ui.add(egui::Label::new(error).wrap().selectable(true));
                }
                if !wide {
                    ui.small(tr("Files and sidecars stay in place. Edit → Undo restores the old links."));
                }
                if wide {
                    if reference {
                        ui.spacing_mut().item_spacing.x = 14.0;
                    }
                    // Measure card contents in the same scroll body as the
                    // exact paths. Long localized facts may still scroll.
                    ui.columns(2, |columns| {
                        for (column, card) in columns.iter_mut().zip(cards) {
                            path_card(column, card, preview_height, reference, height);
                        }
                    });
                } else {
                    for card in cards {
                        path_card(ui, card, preview_height, false, height);
                    }
                }
            },
        );
    if real(ui) {
        crate::widgets::register_geometry(ui.ctx(), "repair:comparison", scroll.inner_rect.intersect(ui.clip_rect()));
    }
}

fn record_row(app: &LightcraftApp, ui: &mut egui::Ui, record: &Value, selected: &mut Vec<u64>, can_select: bool, wide: bool, reference: bool) {
    use craft::ui::choice::Checkbox;
    use craft::ui::contract::{Bind, Props as _, Show as _};
    let Some(id) = record["id"].as_u64() else { return };
    let name = record["fileName"].as_str().unwrap_or_default();
    let copy = record["copyName"].as_str().unwrap_or_default();
    let pending = !record["xmpPending"].is_null() || app.session.catalog.xmp_pending(PhotoId(id)).is_some();
    let eligible = can_select && !pending;
    let mut checked = selected.contains(&id);
    let label = if copy.is_empty() { format!("{name} · #{id}") } else { format!("{name} · {copy} · #{id}") };
    let margin = if reference { egui::Margin::symmetric(14, 6) } else { egui::Margin::same(if wide { 6 } else { 3 }) };
    card_frame(ui, margin, reference).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.set_min_height(if wide { 30.0 } else { 22.0 });
        let shown = ui
            .add_enabled_ui(eligible, |ui| {
                Checkbox::new(Bind::bound(&mut checked)).id_salt(("relinkGroup", id)).label(label).enabled(eligible).show(ui)
            })
            .inner;
        if real(ui) && ui.is_enabled() && eligible {
            if checked && !selected.contains(&id) {
                selected.push(id);
            }
            if !checked {
                selected.retain(|s| *s != id);
            }
        }
        if real(ui) {
            crate::widgets::register_response(format!("check:relinkGroup:{id}"), shown.response.interact_rect, &shown.response);
        }
        if pending {
            ui.label(tr("Pending XMP write — cannot relink this record."));
        }
    });
}

fn summary_words(count: usize, unchanged: usize) -> [egui::WidgetText; 2] {
    [
        egui::RichText::new(crate::i18n::tr_format!("{count} record{} selected", crate::i18n::plural_s(count), count = count)).strong().into(),
        crate::i18n::tr_format!("{unchanged} unchanged", unchanged = unchanged).into(),
    ]
}

/// Reserve the actual localized summary layout in the visible body, before allocating the scrolling records.
/// Reserve its worst case across selection changes so clicking a checkbox cannot move that checkbox under the pointer.
fn summary_height(ui: &egui::Ui, total: usize) -> f32 {
    let [selected, unchanged] = summary_words(total.max(2), total);
    let width = ui.available_width().max(1.0);
    let spacing = ui.spacing().item_spacing;
    let row = ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Body));
    let measure = |text: egui::WidgetText, wrap| text.into_galley(ui, Some(wrap), width, egui::TextStyle::Body).size();
    let a = measure(selected.clone(), egui::TextWrapMode::Extend);
    let b = measure(unchanged.clone(), egui::TextWrapMode::Extend);
    let labels = if a.x + spacing.x + b.x <= width {
        row.max(a.y).max(b.y)
    } else {
        row.max(measure(selected, egui::TextWrapMode::Wrap).y) + spacing.y + row.max(measure(unchanged, egui::TextWrapMode::Wrap).y)
    };
    (labels + 10.0).ceil()
}

fn selection_summary(ui: &mut egui::Ui, rect: egui::Rect, count: usize, total: usize) {
    // The summary is an independent body-bottom region, not ordinary layout
    // after the scroll area. Its own clip keeps the text above the SDK footer.
    let mut summary =
        ui.new_child(egui::UiBuilder::new().id_salt("relinkGroupSummary").max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
    summary.set_clip_rect(rect.intersect(ui.clip_rect()));
    let divider = crate::theme::ShellPalette::current(ui.ctx()).divider;
    summary.painter().hline(rect.x_range(), rect.top() + 1.0, egui::Stroke::new(1.0, divider));
    summary.add_space(4.0);
    summary.horizontal_wrapped(|ui| {
        for label in summary_words(count, total.saturating_sub(count)) {
            ui.label(label);
        }
    });
    if real(ui) {
        crate::widgets::register_geometry(ui.ctx(), "repair:summary", rect);
    }
}

fn review_heading(ui: &mut egui::Ui, wide: bool, reference: bool) {
    if reference {
        let screen = ui.ctx().content_rect();
        let palette = crate::theme::ShellPalette::current(ui.ctx());
        ui.add_space((screen.top() + 79.0 - ui.cursor().top()).max(0.0));
        let title = ui.label(egui::RichText::new(tr("Relink a missing photo")).size(32.0).strong().color(palette.text));
        if real(ui) {
            crate::widgets::register_geometry(ui.ctx(), "repair:heading", title.rect.intersect(ui.clip_rect()));
        }
        ui.label(
            egui::RichText::new(tr("Identity was not verified. Choose only the records that should point to this file."))
                .size(15.0)
                .color(palette.muted),
        );
        ui.label(
            egui::RichText::new(tr("Only catalog links change. Files and sidecars stay in place. Edit → Undo restores the old links."))
                .size(13.0)
                .color(palette.muted),
        );
        ui.add_space((screen.top() + 169.0 - ui.cursor().top()).max(0.0));
    } else if wide {
        ui.label(tr("Identity was not verified. Choose only the records that should point to this file."));
        ui.small(tr("Only catalog links change. Files and sidecars stay in place. Edit → Undo restores the old links."));
    } else {
        ui.small(tr("Identity was not verified. Only catalog links change."));
    }
}

fn review_body(app: &LightcraftApp, ui: &mut egui::Ui, dialog: &mut Dialog, body_max: f32) {
    let Dialog::RelinkGroup { library, review, selected, error } = dialog else { return };
    let top = ui.cursor().top();
    let wide = ui.available_width() >= 740.0 && body_max >= 380.0;
    let current = *library == app.session.library_generation();
    let reference = wide && reference_wide(ui) && body_max >= 660.0;
    review_heading(ui, wide, reference);
    if error.is_some() {
        ui.label(tr("Start a fresh review: close this dialog and choose the replacement file again."));
    } else if !current {
        ui.label(tr("The library changed. Start a fresh review."));
    }

    // Keep both independent scrolling regions and the summary (outside
    // either scroll) reachable at compact scale. Comparison cannot consume
    // the record list, nor can long paths move the SDK confirmation footer.
    let total = rows(review).count();
    let footer_height = summary_height(ui, total);
    let room = remaining(ui, top, body_max);
    let target = if reference {
        416.0
    } else if wide {
        (room * 0.63).min(390.0)
    } else {
        (room * 0.45).min(130.0)
    };
    // At 400×300 the two scroll areas otherwise compete for egui's default
    // 64pt minimum. Reserve one full record row, its heading and gaps,
    // plus the measured summary before allocating the comparison.
    let row_min = ui.spacing().interact_size.y.max(22.0) + 14.0;
    let heading = ui.text_style_height(&egui::TextStyle::Body).max(if wide { 20.0 } else { 14.0 });
    let for_list = footer_height + row_min + heading + 3.0 * ui.spacing().item_spacing.y;
    let reserved = (if wide { 148.0_f32 } else { 94.0 }).max(for_list);
    let height = target.min((room - reserved).max(1.0)).max(1.0);
    comparison(app, ui, *library, review, ComparisonLayout { wide, height, reference }, error.as_deref());
    if reference {
        // Leave the measured summary and at least a record row reachable;
        // taller translations or a changed SDK footer consume the gap first.
        let gap = (ui.ctx().content_rect().top() + 610.0 - ui.cursor().top()).max(0.0);
        ui.add_space(gap.min((remaining(ui, top, body_max) - for_list).max(0.0)));
    }
    ui.label(
        egui::RichText::new(tr(if wide { "Which catalog records should point to this file?" } else { "Select catalog records" }))
            .size(if wide { 20.0 } else { 14.0 })
            .strong(),
    );
    if reference {
        let gap = (ui.ctx().content_rect().top() + 651.0 - ui.cursor().top()).max(0.0);
        ui.add_space(gap.min((remaining(ui, top, body_max) - footer_height - row_min - 2.0 * ui.spacing().item_spacing.y).max(0.0)));
    }
    let visible = remaining(ui, top, body_max);
    let summary_height = footer_height.min(visible);
    let body_bottom = ui.cursor().top() + visible;
    let available = ui.available_rect_before_wrap();
    let summary_rect =
        egui::Rect::from_min_max(egui::pos2(available.left(), body_bottom - summary_height), egui::pos2(available.right(), body_bottom));
    let room = (summary_rect.top() - ui.cursor().top() - ui.spacing().item_spacing.y).max(1.0);
    let scroll = egui::ScrollArea::vertical().id_salt("relinkGroupRows").max_height(room).min_scrolled_height(0.0).auto_shrink([false, false]).show(
        ui,
        |ui| {
            for record in rows(review) {
                record_row(app, ui, record, selected, current && error.is_none(), wide, reference);
            }
        },
    );
    if real(ui) {
        crate::widgets::register_geometry(ui.ctx(), "repair:rows", scroll.inner_rect.intersect(ui.clip_rect()));
    }
    selection_summary(ui, summary_rect, selected.len(), total);
}

/// Larger real buttons inside the SDK's existing measured footer. The
/// reservation is layout only; it never creates an extra action or hit.
pub(crate) fn reference_footer(ui: &mut egui::Ui, salt: egui::Id, buttons: &[super::FooterSpec]) -> (Option<usize>, Vec<egui::Response>) {
    use craft::theme::Variant;
    use craft::ui::buttons::Button;
    use craft::ui::contract::{Props as _, Show as _};
    if buttons.len() != 2 || !reference_wide(ui) {
        return super::footer_button_responses(ui, salt, buttons);
    }
    let tokens = crate::theme::Tokens::get(ui.ctx());
    let ink = crate::theme::ShellPalette::current(ui.ctx()).text;
    let width =
        |at: usize, minimum: f32| (ui.painter().layout_no_wrap(buttons[at].label.clone(), tokens.font(14.0), ink).size().x + 28.0).max(minimum);
    let cancel_w = width(0, 122.0);
    let confirm_w = width(1, 196.0);
    let total_w = cancel_w + 12.0 + confirm_w + 22.0;
    if total_w > ui.available_width() + 1.0 {
        return super::footer_button_responses(ui, salt, buttons);
    }
    // At 1440×900 the real footer's content ends at y≈892. A 100pt
    // region puts the 47pt action row near y793, with breathing room below
    // instead of a fake design disclaimer. The SDK accounts for the full
    // measured height before reserving the body/list and summary.
    let (_, area) = ui.allocate_space(egui::vec2(total_w, 100.0));
    let cancel = egui::Rect::from_min_size(area.min, egui::vec2(cancel_w, 47.0));
    let confirm = egui::Rect::from_min_size(egui::pos2(cancel.right() + 12.0, area.top()), egui::vec2(confirm_w, 47.0));
    let mut picked = None;
    let mut responses = Vec::new();
    let salt = egui::Id::unique(salt);
    for (at, (button, rect)) in buttons.iter().zip([cancel, confirm]).enumerate() {
        let variant = if button.primary {
            Variant::PRIMARY
        } else if normal_paper(ui.ctx()) {
            craft::ui::buttons::FILLED
        } else {
            Variant::SECONDARY
        };
        let shown =
            Button::new(button.label.clone()).id_salt((salt, button.name.as_str())).enabled(button.enabled).variant(variant).show_at(ui, rect);
        if real(ui) {
            crate::widgets::register_response(button.name.clone(), shown.response.rect, &shown.response);
            if button.enabled && ui.is_enabled() && (shown.clicked() || crate::widgets::same_pass_click(&shown.response)) {
                picked = Some(at);
            }
            responses.push(shown.response.clone());
        }
    }
    (picked, responses)
}

pub(crate) fn body(app: &LightcraftApp, ui: &mut egui::Ui, dialog: &mut Dialog, body_max: f32) {
    if reference_wide(ui) && normal_paper(ui.ctx()) && real(ui) {
        ui.painter().rect_filled(ui.clip_rect(), 0.0, egui::Color32::from_rgb(247, 247, 243));
    }
    let inset = if ui.available_width() >= 740.0 { 22 } else { 4 };
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(inset, 0)).show(ui, |ui| review_body(app, ui, dialog, body_max));
}
