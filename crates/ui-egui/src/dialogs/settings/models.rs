//! Local model setup. Rendering consumes a host-logic snapshot; an accepted live action is dispatched after layout.
use super::{Tokens, controls, heading};
use crate::{LightcraftApp, i18n::tr};
use craft::theme::TypeRole;
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) struct ModelUiCache {
    snapshot: Option<Value>,
    next: f64,
    pub(crate) dirty: bool,
    was_settings: bool,
    pub(crate) focus: Option<&'static str>,
    serial: u64,
    local: Option<LocalReceipt>,
    remote: Option<RemoteReceipt>,
    checking: Option<LocalCheck>,
}
#[derive(Clone)]
struct Consent {
    pass: u64,
    opening: u64,
    epoch: u64,
    revision: u64,
    items: Vec<Value>,
    local_serial: Option<u64>,
    local_checked: bool,
    remember: bool,
}
pub(super) enum Action {
    Detail(&'static str),
    SamFolder,
    PrepareSam,
    PrepareCatalog(String),
    CancelSam,
    CancelCatalog,
    AcceptRemote(u64),
    DismissRemote(u64),
    Begin(Value),
    AcceptLocal(u64),
    DismissLocal(u64),
    Forget(String),
    EnableAesthetics,
    DisableAesthetics,
    Cancel,
    Link(String),
}
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub(crate) enum LocalKind {
    Face,
    Denoise,
    Defringe,
}
#[derive(Clone)]
struct LocalReceipt {
    kind: LocalKind,
    serial: u64,
    epoch: u64,
    library: u64,
    path: String,
    info: Value,
}
struct RemoteReceipt {
    serial: u64,
    epoch: u64,
    library: u64,
    offer: RemoteOffer,
}
enum RemoteOffer {
    Sam(Box<lightcraft_engine::segment::ConfiguredSamOffer>),
    Catalog(Box<lightcraft_engine::face_download::FaceCatalogApproval>),
}
impl RemoteOffer {
    fn summary(&self) -> Value {
        match self {
            Self::Sam(o) => o.safe_summary(),
            Self::Catalog(o) => o.safe_summary(),
        }
    }
    fn sam(&self) -> bool {
        matches!(self, Self::Sam(_))
    }
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct LocalCheck {
    serial: u64,
    epoch: u64,
    library: u64,
}
pub(crate) fn retire_local(app: &mut LightcraftApp) {
    let c = &mut app.ai_models_ui;
    c.serial = c.serial.wrapping_add(1);
    c.local = None;
    c.remote = None;
    c.checking = None;
}
pub(crate) fn retire_local_if_pending(app: &mut LightcraftApp) {
    if app.ai_models_ui.local.is_some() || app.ai_models_ui.remote.is_some() || app.ai_models_ui.checking.is_some() {
        retire_local(app);
    }
}
fn models_page(app: &LightcraftApp) -> bool {
    matches!(&app.ui.dialog,Some(crate::state::Dialog::Settings{tab}) if tab=="models")
}
fn remote_current(app: &LightcraftApp) -> Option<&RemoteReceipt> {
    let c = &app.ai_models_ui;
    c.remote.as_ref().filter(|r| {
        models_page(app) && r.serial == c.serial && r.epoch == app.ai_models_settings_epoch && r.library == app.session.library_generation()
    })
}
fn open_remote(app: &mut LightcraftApp, offer: RemoteOffer) -> Result<Value, String> {
    app.run("app.settings", json!({"tab":"models"}))?;
    let c = &mut app.ai_models_ui;
    c.remote = Some(RemoteReceipt { serial: c.serial, epoch: app.ai_models_settings_epoch, library: app.session.library_generation(), offer });
    c.focus = Some("AI Models");
    c.dirty = true;
    Ok(Value::Null)
}
fn prepare_sam(app: &mut LightcraftApp) -> Result<Value, String> {
    let offer = app.session.ai_models_prepare_sam().map_err(|e| e.to_string())?;
    open_remote(app, RemoteOffer::Sam(Box::new(offer)))
}
pub(crate) fn prepare_catalog(app: &mut LightcraftApp, id: &str) -> Result<Value, String> {
    let offer = app.session.ai_models_prepare_catalog(id).map_err(|e| e.to_string())?;
    open_remote(app, RemoteOffer::Catalog(Box::new(offer)))
}
fn accept_remote(app: &mut LightcraftApp, serial: u64) -> Result<Value, String> {
    if !remote_current(app).is_some_and(|r| r.serial == serial) {
        return Err("Review the configured source again.".into());
    }
    let r = app.ai_models_ui.remote.take().ok_or("Review the configured source again.")?;
    retire_local(app);
    match r.offer {
        RemoteOffer::Sam(offer) => {
            let result = app.session.ai_models_accept_sam(*offer, true).map_err(|e| e.to_string())?;
            if result["started"] == true {
                app.ui.sam_downloading = true;
            }
            Ok(result)
        }
        RemoteOffer::Catalog(offer) => app.session.ai_models_accept_catalog(*offer, true).map_err(|e| e.to_string()),
    }
}
fn local_current(app: &LightcraftApp) -> Option<&LocalReceipt> {
    let c = &app.ai_models_ui;
    c.local.as_ref().filter(|r| {
        models_page(app) && r.serial == c.serial && r.epoch == app.ai_models_settings_epoch && r.library == app.session.library_generation()
    })
}
pub(crate) fn open_local(app: &mut LightcraftApp, kind: LocalKind, path: String, info: Value) -> Result<(), String> {
    if path.is_empty() || !info.is_object() {
        return Err("No inspected file to review".into());
    }
    app.run("app.settings", json!({"tab":"models"}))?;
    let c = &mut app.ai_models_ui;
    c.local =
        Some(LocalReceipt { kind, serial: c.serial, epoch: app.ai_models_settings_epoch, library: app.session.library_generation(), path, info });
    c.focus = Some("AI Models");
    c.dirty = true;
    Ok(())
}
pub(crate) fn begin_check(app: &mut LightcraftApp) -> Option<LocalCheck> {
    retire_local(app);
    if !matches!(&app.ui.dialog,Some(crate::state::Dialog::Settings{tab}) if tab=="denoise") {
        return None;
    }
    let token = LocalCheck { serial: app.ai_models_ui.serial, epoch: app.ai_models_settings_epoch, library: app.session.library_generation() };
    app.ai_models_ui.checking = Some(token);
    Some(token)
}
pub(crate) fn current_check(app: &LightcraftApp, t: LocalCheck) -> bool {
    app.ai_models_ui.checking == Some(t)
        && app.ai_models_ui.serial == t.serial
        && app.ai_models_settings_epoch == t.epoch
        && app.session.library_generation() == t.library
        && matches!(&app.ui.dialog,Some(crate::state::Dialog::Settings{tab}) if tab=="denoise")
}
pub(crate) fn finish_check(app: &mut LightcraftApp, t: LocalCheck) -> bool {
    if current_check(app, t) {
        app.ai_models_ui.checking = None;
        true
    } else {
        false
    }
}
pub(crate) fn retire_stale(app: &mut LightcraftApp) {
    if (app.ai_models_ui.remote.is_some() && remote_current(app).is_none())
        || (app.ai_models_ui.local.is_some() && local_current(app).is_none())
        || app.ai_models_ui.checking.is_some_and(|t| !current_check(app, t))
    {
        retire_local(app);
    }
}
#[cfg(test)]
pub(crate) fn local_info(app: &LightcraftApp) -> Option<&Value> {
    local_current(app).map(|r| &r.info)
}
fn local_allowed(r: &LocalReceipt) -> bool {
    match r.kind {
        LocalKind::Face => {
            matches!(r.info["kind"].as_str(), Some("known" | "draft"))
                && matches!(r.info["model"]["role"].as_str(), Some("detector" | "embedder"))
                && r.info["approvalTerms"].is_object()
        }
        LocalKind::Denoise => r.info["kind"] == "model" && r.info["model"].is_object() && r.info["alreadyInstalled"] != true,
        LocalKind::Defringe => r.info["id"].is_string() && r.info["licence"].is_string(),
    }
}
const GROUPS: &[(&str, &[&str], Option<&str>)] = &[
    ("Face readings", &["yunet-2023mar"], Some("faces")),
    ("RAW denoise", &["rawnind-bayer-rawmakase", "builtin"], Some("denoise")),
    ("Aesthetics", &["idealo-nima-mobilenetv1-aesthetic-keras216-canonical-v1"], Some("aesthetics")),
    ("AI masks", &["sam3"], Some("sam")),
    ("AI defringe", &["ai-defringe"], Some("aidefringe")),
    ("People recognition", &["sface-2021dec", "auraface-v1"], Some("faces")),
];
pub(crate) fn model_group(id: &str) -> Option<&'static str> {
    if id == "people" {
        return Some("People recognition");
    }
    GROUPS.iter().find(|(_, ids, _)| ids.contains(&id)).map(|(name, _, _)| *name)
}
impl ModelUiCache {
    pub(crate) fn session_accepted(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|s| s["aesthetics"]["sessionAccepted"] == true)
    }
}
fn size(n: u64) -> String {
    if n >= 1_000_000_000 { format!("{:.2} GB", n as f64 / 1e9) } else { format!("{:.2} MB", n as f64 / 1e6) }
}
fn status(row: &Value) -> &'static str {
    match row["state"].as_str() {
        Some("installed") => "Installed",
        Some("embedded") if row["id"] == "builtin" => "Built in",
        Some("embedded") => "Included",
        Some("queued") => "Queued",
        Some("downloading") => "Downloading",
        Some("installing") => "Installing",
        Some("failed") => "Failed",
        Some("cancelled") => "Cancelled",
        Some("missing") => match row["kind"].as_str() {
            Some("recommended") => "Available",
            Some("optional") => "Optional",
            Some("manual" | "gated") => "Setup required",
            _ => "Unavailable",
        },
        _ => "Unavailable",
    }
}
fn live(ui: &egui::Ui) -> bool {
    controls::live(ui) && ui.is_enabled() && !super::reading_for_filter(ui.ctx()) && !ui.ctx().will_discard()
}
fn button(ui: &mut egui::Ui, id: &str, label: &str, enabled: bool) -> bool {
    controls::button(ui, id, label, enabled) && live(ui)
}
/// Follow an actual keyboard focus transition inside this model scroll body.
/// The body-only registry slice is important: the fixed approval bar, Settings
/// tabs and Close share this dialog layer and can geometrically overlap the
/// body's *unclipped* layout. They must not ask this scroll area to move.
fn reveal_model_body_focus(ui: &mut egui::Ui, first_hit: usize, state_key: egui::Id) {
    if !live(ui) {
        return;
    }
    let ctx = ui.ctx().clone();
    let focused = ctx.memory(|m| m.focused());
    let target = ctx.data_mut(|d| {
        let focus = focused?;
        let registry = d.get_temp_mut_or_default::<crate::widgets::Registry>(egui::Id::unique("lc-registry"));
        let (name, _) =
            registry.hits.get(first_hit..)?.iter().rev().find(|(_, hit)| hit.id == focus && hit.enabled && hit.layer_id == ui.layer_id())?;
        let (_, bounds) = registry.rects.iter().rev().find(|(id, _)| id == name)?;
        (bounds.is_finite() && bounds.is_positive()).then_some((focus, *bounds))
    });
    let now = target.map(|(id, _)| id);
    let before = ui.data_mut(|d| {
        let before = d.get_temp::<Option<egui::Id>>(state_key).flatten();
        d.insert_temp(state_key, now);
        before
    });
    // Reuse the existing host input hooks: do not chase old focus when a
    // person wheels the page, or move a control during its pointer gesture.
    if before == now
        || !crate::panels::scroll_focus::walked(&ctx)
        || !crate::panels::scroll_focus::focus_by_keys(&ctx)
        || ui.input(|i| i.pointer.any_pressed() || i.pointer.any_down())
    {
        return;
    }
    if let Some((_, bounds)) = target
        && !ui.clip_rect().contains_rect(bounds)
    {
        // Keyboard navigation is discrete; reveal before the next keypress.
        // Only scroll geometry changes: focus, selection, links and approval
        // remain owned by the existing real controls.
        ui.scroll_to_rect_animation(bounds, None, egui::style::ScrollAnimation::none());
        ctx.request_discard("model keyboard focus moved outside the visible body");
        ctx.request_repaint();
    }
}
fn primary(ui: &mut egui::Ui, id: &str, label: &str, enabled: bool) -> bool {
    use craft::theme::Variant;
    use craft::ui::buttons::Button;
    use craft::ui::contract::{Props as _, Show as _};
    // Same Settings control owner and real-pass gate as controls::button; only
    // its variant differs. The dispatch still belongs to accepted_action.
    let shown = Button::new(tr(label).to_owned()).id_salt(("settings-button", id)).enabled(enabled).variant(Variant::PRIMARY).show(ui);
    if controls::live(ui) {
        crate::widgets::register_response(format!("button:{id}"), shown.response.rect, &shown.response);
    }
    live(ui) && enabled && shown.clicked()
}
fn caption(ui: &mut egui::Ui, color: egui::Color32, text: impl Into<String>) -> egui::Response {
    ui.add(egui::Label::new(egui::RichText::new(text.into()).font(Tokens::role(ui, TypeRole::Caption)).color(color)).wrap())
}
fn consent_id() -> egui::Id {
    egui::Id::unique("settings-ai-models-consent")
}
pub(super) fn clear_review(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Consent>(consent_id()));
}
fn busy(batch: &Value) -> bool {
    matches!(batch["state"].as_str(), Some("running" | "finishing"))
}
fn link(ui: &mut egui::Ui, label: &str, value: &Value) -> Option<Action> {
    let url = value.as_str()?;
    if ui.link(tr(label)).clicked() && live(ui) { Some(Action::Link(url.to_owned())) } else { None }
}

/// One refresh on entering Settings, then paced only on model details or during setup.
pub(crate) fn refresh(app: &mut LightcraftApp, ctx: &egui::Context, now: f64, running: bool) {
    let any = matches!(&app.ui.dialog, Some(crate::state::Dialog::Settings { .. }));
    let models = matches!(&app.ui.dialog,Some(crate::state::Dialog::Settings{tab}) if super::canonical_tab(tab)=="models");
    let cache = &mut app.ai_models_ui;
    if !models {
        cache.focus = None;
    }
    let opened = any && !cache.was_settings;
    cache.was_settings = any;
    let previous_busy = cache.snapshot.as_ref().is_some_and(|s| busy(&s["batch"]));
    let previous_sam = cache.snapshot.as_ref().is_some_and(|s| s["samSetup"]["download"]["running"] == true);
    let needed = models || running || previous_busy || previous_sam;
    if cache.dirty || opened || (needed && now >= cache.next) || (previous_busy && !running) {
        cache.snapshot = Some(app.session.ai_models_snapshot());
        cache.dirty = false;
        cache.next = now + 0.4;
        ctx.request_repaint();
    }
    if needed {
        ctx.request_repaint_after(std::time::Duration::from_millis(400));
    }
}
fn offer_id(e: &Value) -> Option<&str> {
    e["offer"]["id"].as_str()
}
fn download_bytes(e: &Value) -> u64 {
    if e["action"] == "acceptThisSession" { 0 } else { e["offer"]["sizeBytes"].as_u64().unwrap_or(0) }
}
fn canonical(offers: &[Value], selected: &[Value]) -> Vec<Value> {
    offers.iter().filter(|e| selected.contains(e)).cloned().collect()
}
pub(super) fn draw(app: &LightcraftApp, ui: &mut egui::Ui, t: &Tokens) -> Option<Action> {
    draw_impl(app, ui, t, None)
}
pub(super) fn draw_pinned(app: &LightcraftApp, ui: &mut egui::Ui, t: &Tokens, height: f32) -> Option<Action> {
    draw_impl(app, ui, t, Some(height))
}
fn intro(ui: &mut egui::Ui, t: &Tokens, snap: &Value, batch: &Value) {
    heading(ui, t, "AI Models");
    caption(
        ui,
        t.text_label,
        tr(if snap["samSetup"]["remoteConfigured"] == true {
            "Local models · External mask worker configured separately"
        } else {
            "Photo processing stays on this computer."
        }),
    );
    if snap.is_null() {
        ui.label(tr("Loading model status…"));
    }
    if snap["approvalStorage"] == "unavailable" {
        ui.colored_label(t.error, tr("Saved approvals could not be read or written. Review model approval storage before retrying."));
    }
    if let Some(state) = snap["customSetup"]["state"].as_str()
        && matches!(state, "failed" | "cancelled" | "installed")
    {
        ui.label(format!(
            "{} · {}",
            snap["customSetup"]["name"].as_str().unwrap_or("Configured model"),
            tr(match state {
                "failed" => "Setup incomplete",
                "cancelled" => "Cancelled",
                _ => "Installed",
            })
        ));
    }
    if !busy(batch)
        && let Some(e) = batch["error"].as_str().filter(|x| !x.is_empty())
    {
        ui.colored_label(t.error, e);
    }
}
fn draw_impl(app: &LightcraftApp, ui: &mut egui::Ui, t: &Tokens, pinned_height: Option<f32>) -> Option<Action> {
    let top = ui.cursor().top();
    let snap = app.ai_models_ui.snapshot.as_ref().unwrap_or(&Value::Null);
    let offers = snap["approvalOffers"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let batch = &snap["batch"];
    let pass = ui.ctx().cumulative_pass_nr();
    let epoch = app.ai_models_settings_epoch;
    let real = live(ui);
    // The dialog's sizing pass shares the real scroll offset. Measure the
    // same expanded disclosure geometry, or it clamps scrolling at the
    // collapsed body's maximum. Project only the visual opening identity,
    // never selections, revision, local consent or action authority.
    let current =
        || ui.data(|d| d.get_temp::<Consent>(consent_id())).filter(|r| r.epoch == epoch && (r.pass == pass || r.pass.checked_add(1) == Some(pass)));
    let opening = current().map_or(pass, |r| r.opening);
    let mut s = (if real { current() } else { None }).unwrap_or(Consent {
        pass,
        opening,
        epoch,
        revision: 0,
        items: Vec::new(),
        local_serial: None,
        local_checked: false,
        remember: true,
    });
    let local = local_current(app);
    let remote = remote_current(app);
    let pending = local.is_some() || remote.is_some();
    let serial = local.map(|r| r.serial).or_else(|| remote.map(|r| r.serial));
    let sam_running = snap["samSetup"]["download"]["running"] == true;
    let custom_running = snap["customSetup"]["running"] == true;
    let running = busy(batch) || sam_running || custom_running;
    if s.local_serial != serial {
        s.local_serial = serial;
        s.local_checked = false;
        s.items.clear();
        s.revision = s.revision.wrapping_add(1);
    }
    if pending {
        s.items.clear();
    }
    let prior = canonical(offers, &s.items);
    if running {
        s.items.clear();
        s.local_checked = false;
    } else if prior != s.items {
        s.items = prior;
        s.revision = s.revision.wrapping_add(1);
    }
    let before = s.items.clone();
    let before_local = s.local_checked;
    let before_remember = s.remember;
    let storage_ready = snap["approvalStorage"] == "ready";
    let mut action = None;
    let mut accept = false;
    if !running
        && !pending
        && matches!(snap["customSetup"]["state"].as_str(), Some("failed" | "cancelled"))
        && let Some(id) = snap["customSetup"]["id"].as_str()
        && button(ui, "modelsReviewCatalogAgain", "Review and retry configured model", true)
    {
        action = Some(Action::PrepareCatalog(id.to_owned()));
    }
    if pinned_height.is_none() {
        intro(ui, t, snap, batch);
    }
    let has_chrome = running || pending || !offers.is_empty();
    let bar_min = ui.cursor().min;
    let bar_right = bar_min.x + ui.available_width();
    if custom_running {
        let d = &snap["customSetup"];
        let done = d["doneBytes"].as_u64().unwrap_or(0);
        let total = d["totalBytes"].as_u64().unwrap_or(0);
        ui.label(d["name"].as_str().unwrap_or("Configured face model"));
        if total > 0 {
            crate::progress::Progress::new(crate::progress::fraction_of(done.min(total), total))
                .label(format!("{} / {}", size(done.min(total)), size(total)))
                .widget("progress:catalogDownload")
                .show(ui);
        }
        if button(ui, "modelsCancelCatalog", "Cancel download", true) {
            action = Some(Action::CancelCatalog);
        }
    } else if sam_running {
        let d = &snap["samSetup"]["download"];
        let done = d["done"].as_u64().unwrap_or(0);
        let total = d["total"].as_u64().unwrap_or(0);
        if total > 0 {
            crate::progress::Progress::new(crate::progress::fraction_of(done.min(total), total))
                .label(format!("SAM 3 · {} / {}", size(done.min(total)), size(total)))
                .widget("progress:samDownload")
                .show(ui);
        }
        if button(ui, "samCancel", "Cancel download", true) {
            action = Some(Action::CancelSam);
        }
    } else if busy(batch) {
        let done = batch["doneBytes"].as_u64().unwrap_or(0);
        let total = batch["totalBytes"].as_u64().unwrap_or(0);
        if total > 0 {
            crate::progress::Progress::new(crate::progress::fraction_of(done.min(total), total))
                .label(format!("{} / {}", size(done.min(total)), size(total)))
                .widget("progress:modelsBatch")
                .show(ui);
        }
        ui.label(tr(if batch["state"] == "finishing" { "Installing…" } else { "Getting models…" }));
        if button(ui, "modelsCancel", if batch["state"] == "finishing" { "Cancel remaining downloads" } else { "Cancel" }, true) {
            action = Some(Action::Cancel);
        }
    } else {
        if pending || !offers.is_empty() {
            ui.push_id(("models-approval", s.epoch, s.opening, s.revision, serial), |ui| {
                ui.horizontal_wrapped(|ui| {
                    if !pending
                        && button(
                            ui,
                            "modelsSelectRecommended",
                            "Select recommended",
                            offers.iter().any(|e| matches!(offer_id(e), Some("yunet-2023mar" | "rawnind-bayer-rawmakase"))),
                        )
                    {
                        for e in offers.iter().filter(|e| matches!(offer_id(e), Some("yunet-2023mar" | "rawnind-bayer-rawmakase"))) {
                            if !s.items.contains(e) {
                                s.items.push(e.clone());
                            }
                        }
                    }
                    if button(ui, "modelsClearSelected", "Clear", !before.is_empty() || before_local) {
                        s.items.clear();
                        s.local_checked = false;
                    }
                    let ready = if let Some(r) = local {
                        before_local && local_allowed(r)
                    } else if remote.is_some() {
                        before_local
                    } else {
                        !before.is_empty()
                    };
                    accept = primary(ui, "modelsAcceptSelected", "Accept selected", ready);
                    if pending && before_local {
                        ui.label(if let Some(r) = remote {
                            format!("1 model · {}", size(r.offer.summary()["sizeBytes"].as_u64().unwrap_or(0)))
                        } else {
                            tr("1 file · No download").to_owned()
                        });
                    } else if !before.is_empty() {
                        let n = before.iter().map(download_bytes).sum::<u64>();
                        caption(
                            ui,
                            t.text_label,
                            format!("{} selected · {}", before.len(), if n == 0 { tr("No download").to_owned() } else { size(n) }),
                        );
                    } else if !pending {
                        caption(ui, t.text_dim, tr("No models selected"));
                    }
                });
                if !pending && storage_ready && before.iter().any(|e| e["action"] == "installOnly") {
                    let _ = super::check(ui, "modelsRememberSelected", &mut s.remember, "Remember approvals for future feature downloads");
                }
            });
        }
    }
    if pinned_height.is_some() && has_chrome && live(ui) {
        crate::widgets::register(ui, "settings:modelsApprovalBar", egui::Rect::from_min_max(bar_min, egui::pos2(bar_right, ui.cursor().top())));
    }
    {
        let body_focus_key = egui::Id::unique(("models-body-focus", s.epoch, s.opening));
        let mut body = |ui: &mut egui::Ui, scroll_spacing: f32| {
            // The original CTA pointer may now be underneath the modal.
            // Only a wheel event owned by the actual scroll-body layer and
            // clip preempts a pending face reveal. Observe it before row
            // drawing, even if this real pass will later be discarded.
            if controls::live(ui)
                && ui.is_enabled()
                && !super::reading_for_filter(ui.ctx())
                && (super::face_landing_pending(ui.ctx()) || app.ai_models_ui.focus == Some("Face readings"))
                && ui.rect_contains_pointer(ui.clip_rect())
            {
                super::face_landing_note_motion(ui.ctx(), epoch);
            }
            if pinned_height.is_some() {
                intro(ui, t, snap, batch);
            }
            if let Some(r) = local
                && let Some(a) = draw_local(ui, t, r, &mut s, !running)
            {
                action = Some(a);
            }
            if let Some(r) = remote
                && let Some(next) = draw_remote(ui, t, r, &mut s, !running)
            {
                action = Some(next);
            }
            if let Some(next) = draw_rows(
                ui,
                t,
                snap,
                offers,
                &mut s,
                ModelRowOptions {
                    selectable: !running && !pending,
                    sam_folder: crate::menus::ui_enabled(app, "app.openSamModelFolder"),
                    scroll_spacing,
                },
            ) {
                action = Some(next);
            }
        };
        if let Some(height) = pinned_height {
            let gap = craft::ui::runtime::env::Env::of(ui).tokens.space.gap;
            if has_chrome {
                ui.add_space(gap.tight);
                ui.separator();
            }
            let remaining = (height - (ui.cursor().top() - top)).max(1.0);
            ui.spacing_mut().scroll.dormant_handle_opacity = 0.6;
            let area = egui::ScrollArea::vertical()
                .id_salt(("settings-page", "models"))
                .max_height(remaining)
                .min_scrolled_height(remaining)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(gap.tight);
                    if ui
                        .data(|d| d.get_temp::<(&'static str, String)>(egui::Id::unique(super::GOTO)))
                        .is_some_and(|(to, section)| to == "models" && section.is_empty())
                    {
                        ui.scroll_to_cursor(Some(egui::Align::TOP));
                    }
                    let first_body_hit = live(ui)
                        .then(|| ui.data_mut(|d| d.get_temp_mut_or_default::<crate::widgets::Registry>(egui::Id::unique("lc-registry")).hits.len()));
                    // Keep trailing controls and sizes clear of the scrollbar.
                    // The fixed approval bar and footer keep their original room.
                    let scroll_spacing = ui.spacing().item_spacing.y;
                    egui::Frame::NONE.inner_margin(egui::Margin { left: 0, right: 8, top: 0, bottom: 0 }).show(ui, |ui| body(ui, scroll_spacing));
                    if let Some(start) = first_body_hit {
                        reveal_model_body_focus(ui, start, body_focus_key);
                    }
                    crate::widgets::register(ui, "settings:page", ui.min_rect());
                });
            crate::widgets::register(ui, "settings:pageRoom", area.inner_rect);
            // The app drains the per-pass registry before egui's end-pass
            // hooks. A test of a late discard needs a same-pass witness
            // from the real detector row and actual scroll body, not that
            // now-empty registry or a response from the preceding pass.
            #[cfg(test)]
            if live(ui)
                && super::face_landing_pending(ui.ctx())
                && super::face_landing_epoch(ui.ctx()) == Some(epoch)
                && ui.ctx().data(|d| {
                    d.get_temp::<crate::widgets::Registry>(egui::Id::unique("lc-registry")).is_some_and(|r| {
                        r.rects.iter().any(|(id, _)| id == "models:row:yunet-2023mar") && r.rects.iter().any(|(id, _)| id == "settings:pageRoom")
                    })
                })
            {
                let ctx = ui.ctx();
                let drawn = (epoch, ctx.cumulative_frame_nr(), ctx.current_pass_index());
                ctx.data_mut(|d| d.insert_temp(egui::Id::unique("test-face-model-row-room-drawn"), drawn));
            }
        } else {
            let scroll_spacing = ui.spacing().item_spacing.y;
            body(ui, scroll_spacing);
        }
    }
    s.items = canonical(offers, &s.items);
    // The summary was painted for before; a same-batch checkbox change retires that accept.
    if s.items != before || s.local_checked != before_local || s.remember != before_remember {
        s.revision = s.revision.wrapping_add(1);
        if real {
            ui.ctx().request_repaint();
        }
    } else if accept && real && action.is_none() {
        action = accepted_action(&mut s, local, remote, &before, before_local, before_remember, storage_ready);
        s.revision = s.revision.wrapping_add(1);
    }
    if real {
        ui.data_mut(|d| {
            s.pass = pass;
            d.insert_temp(consent_id(), s);
        });
    }
    action
}
/// Commit intent only after draw_impl has checked the single live acceptance and
/// compared the still-current selection with the exact summary that was painted.
fn accepted_action(
    s: &mut Consent,
    local: Option<&LocalReceipt>,
    remote: Option<&RemoteReceipt>,
    before: &[Value],
    before_local: bool,
    before_remember: bool,
    storage_ready: bool,
) -> Option<Action> {
    if let Some(r) = local {
        return (before_local && local_allowed(r)).then(|| {
            s.local_checked = false;
            Action::AcceptLocal(r.serial)
        });
    }
    if let Some(r) = remote {
        return before_local.then(|| {
            s.local_checked = false;
            Action::AcceptRemote(r.serial)
        });
    }
    if before.is_empty() {
        return None;
    }
    let remember: Vec<_> = before.iter().filter(|e| e["action"] == "installOnly").filter_map(offer_id).collect();
    let request = if storage_ready && before_remember && !remember.is_empty() {
        json!({"schema":1,"items":before,"acknowledged":true,"remember":remember})
    } else {
        json!({"schema":1,"items":before,"acknowledged":true})
    };
    s.items.clear();
    Some(Action::Begin(request))
}
fn draw_local(ui: &mut egui::Ui, t: &Tokens, r: &LocalReceipt, s: &mut Consent, selectable: bool) -> Option<Action> {
    let mut action = None;
    heading(ui, t, "Selected model file");
    let info = &r.info;
    let model = if r.kind == LocalKind::Defringe { info } else { &info["model"] };
    let filename =
        info["fileName"].as_str().or_else(|| std::path::Path::new(&r.path).file_name().and_then(|f| f.to_str())).unwrap_or("Selected file");
    ui.strong(model["name"].as_str().unwrap_or(filename));
    ui.label(filename).on_hover_text(&r.path);
    if let Some(n) = info["sizeBytes"].as_u64() {
        ui.label(size(n));
    }
    if let Some(v) = model["version"].as_str() {
        ui.label(v);
    }
    let licence = &model["licence"];
    if let Some(name) = licence.as_str().or_else(|| licence["name"].as_str()) {
        ui.label(name);
    }
    if let Some(notice) = model["notice"].as_str().or_else(|| licence["notice"].as_str()) {
        ui.label(notice);
    }
    if let Some(c) = licence["commercial"].as_str() {
        let label = match c {
            "no" => "Non-commercial use only",
            "yes" if licence["name"].as_str().is_some_and(|n| n.starts_with("GPL")) => "Commercial use subject to GPL conditions",
            "yes" => "Commercial use allowed",
            _ => "Commercial use is not established",
        };
        ui.label(tr(label));
    }
    if info["ignoredManifest"] == true {
        ui.label(tr("The adjacent denoise-model.json was ignored because it is unreadable or does not describe this model file. The catalog model and its terms are shown here."));
    }
    let catalog = &info["catalogIdentity"];
    if let (Some(id), Some(version), Some(cid), Some(cv)) =
        (model["id"].as_str(), model["version"].as_str(), catalog["id"].as_str(), catalog["version"].as_str())
    {
        ui.label(format!(
            "The adjacent manifest installs {id} ({version}). To restore {cid} ({cv}), import the ONNX from a folder without that manifest."
        ));
    }
    if let Some(p) = model["provenance"].as_str() {
        ui.label(p);
    }
    for a in info["assumptions"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        ui.label(a);
    }
    if let Some(reason) = info["reason"].as_str() {
        ui.colored_label(t.error, reason);
    }
    if info["alreadyInstalled"] == true && r.kind == LocalKind::Denoise {
        ui.label(tr("Remove the installed model before installing a replacement."));
    }
    match r.kind {
        LocalKind::Face => ui.label(tr(
            "Installs a local copy. Replacing a selected recognition model requires disabling recognition first. This will not enable recognition.",
        )),
        LocalKind::Denoise => ui.label(tr("Installs locally without changing the default or saved edits.")),
        LocalKind::Defringe => ui.label(tr("Photos already using AI Defringe may use this replacement. This does not turn AI Defringe on.")),
    };
    ui.horizontal_wrapped(|ui| {
        if let Some(a) = link(ui, "Licence", if r.kind == LocalKind::Defringe { &model["url"] } else { &licence["url"] }) {
            action = Some(a);
        }
        if let Some(a) = link(ui, "Source", &model["source"]) {
            action = Some(a);
        }
    });
    ui.push_id(("model-file", s.epoch, s.opening, r.serial), |ui| {
        if selectable && local_allowed(r) {
            let mut checked = s.local_checked;
            if super::check(ui, "modelsSelectLocal", &mut checked, "Accept this local model's terms") && live(ui) {
                s.local_checked = checked;
            }
        }
        if button(ui, "modelsDismissLocal", "Dismiss file", true) {
            action = Some(Action::DismissLocal(r.serial));
        }
    });
    action
}
fn fixed_link(ui: &mut egui::Ui, id: &str, label: &str, url: &str) -> Option<Action> {
    let r = ui.link(tr(label)).on_hover_text(url);
    if live(ui) {
        crate::widgets::register_response(id, r.rect, &r);
        if r.clicked() {
            return Some(Action::Link(url.to_owned()));
        }
    }
    None
}
const SAM_HELP: &str = concat!(lightcraft_engine::product::website!(), "/blob/main/docs/ai-masks.md#getting-the-model");
fn draw_remote(ui: &mut egui::Ui, t: &Tokens, r: &RemoteReceipt, s: &mut Consent, selectable: bool) -> Option<Action> {
    let mut action = None;
    let offer = r.offer.summary();
    heading(ui, t, "Selected model source");
    ui.strong(offer["name"].as_str().unwrap_or("Configured model"));
    ui.label(size(offer["sizeBytes"].as_u64().unwrap_or(0)));
    if r.offer.sam() {
        ui.label(tr("Review Meta's licence. Publisher authorization stays external."));
        for origin in offer["origins"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            ui.label(origin);
        }
        ui.label(tr("Only use sources you trust. Configured HTTPS origins may receive your existing publisher credential."));
        if let Some(a) = fixed_link(ui, "link:samOfferLicense", "Read the SAM License", lightcraft_engine::segment::LICENSE_URL) {
            action = Some(a);
        }
    } else {
        let m = &offer;
        ui.label(m["licence"]["name"].as_str().unwrap_or(""));
        if let Some(v) = m["version"].as_str() {
            ui.label(v);
        }
        if let Some(o) = m["origin"].as_str() {
            ui.label(o);
        }
        let commercial = m["licence"]["commercial"].as_str().unwrap_or("unknown");
        ui.label(tr(match commercial {
            "yes" => "Commercial use allowed",
            "no" => "Non-commercial use only",
            _ => "Commercial use is not established",
        }));
        if let Some(n) = m["licence"]["notice"].as_str() {
            ui.label(n);
        }
        if let Some(p) = m["provenance"].as_str() {
            ui.label(p);
        }
        ui.label(tr("User-configured catalogue; publisher rights are not verified. Installing it does not enable recognition."));
        if let Some(a) = link(ui, "Licence", &m["licence"]["url"]) {
            action = Some(a);
        }
    }
    ui.push_id(("model-source", s.epoch, s.opening, r.serial), |ui| {
        if selectable {
            let mut checked = s.local_checked;
            if super::check(ui, "modelsSelectRemote", &mut checked, "Accept this model’s terms") && live(ui) {
                s.local_checked = checked;
            }
        }
        if button(ui, "modelsDismissRemote", "Dismiss source", true) {
            action = Some(Action::DismissRemote(r.serial));
        }
    });
    action
}
fn draw_sam_prereq(ui: &mut egui::Ui, snap: &Value, can_select: bool, folder: bool) -> Option<Action> {
    let d = &snap["samSetup"];
    if d["available"] != true {
        return None;
    }
    let mut action = None;
    if d["remoteConfigured"] == true {
        ui.label(tr("An external mask worker is configured. Local setup is optional."));
    }
    if d["localInstalled"] == true {
        return None;
    }
    let t = Tokens::get(ui.ctx());
    caption(
        ui,
        t.caution,
        tr("Meta’s licence applies. Obtain publisher authorization first; review a configured source or use the authorized local files."),
    );
    ui.horizontal_wrapped(|ui| {
        if let Some(a) = fixed_link(ui, "link:samLicense", "Read the SAM License", lightcraft_engine::segment::LICENSE_URL) {
            action = Some(a);
        }
        if let Some(a) = fixed_link(ui, "link:samHelp", "How to install the model", SAM_HELP) {
            action = Some(a);
        }
        if button(ui, "samFolder", "Show model folder", folder) {
            action = Some(Action::SamFolder);
        }
    });
    if d["configuredSourceCount"].as_u64().unwrap_or(0) > 0 {
        if button(ui, "modelsReviewSam", "Review configured source…", can_select && d["folderAvailable"] == true) {
            action = Some(Action::PrepareSam);
        }
    } else {
        caption(ui, t.text_label, tr("No source configured. Put model.safetensors, vocab.json and merges.txt in the model folder."));
    }
    if d["folderAvailable"] != true {
        ui.label(tr("No local model folder configured."));
    }
    if d["download"]["cancelled"] == true {
        ui.label(tr("Stopped. Review and retry to resume."));
    } else if let Some(e) = d["download"]["error"].as_str() {
        ui.label(e);
    }
    action
}
/// Compact, independently readable status/size. Do not use colour alone
/// to indicate admission, installed state or availability.
fn row_status(ui: &mut egui::Ui, t: &Tokens, row: &Value, amount: Option<String>, trailing: bool) {
    let id = row["id"].as_str().unwrap_or("");
    let color = if row["state"] == "failed" { t.error } else { t.text_label };
    if trailing && let Some(amount) = &amount {
        caption(ui, t.text_dim, amount.clone());
    }
    let badge = egui::Frame::new()
        .fill(t.inset)
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(5, 2))
        .show(ui, |ui| caption(ui, color, tr(status(row))));
    if live(ui) {
        crate::widgets::register(ui, format!("models:status:{id}"), badge.response.rect);
    }
    if !trailing && let Some(amount) = amount {
        caption(ui, t.text_dim, amount);
    }
}
/// The checkbox itself owns selection and its accessible model name, rather
/// than making the entire model row a second overlapping target.
fn model_title(ui: &mut egui::Ui, t: &Tokens, row: &Value, entry: Option<&Value>, s: &mut Consent, selectable: bool) {
    let id = row["id"].as_str().unwrap_or("");
    let name = row["name"].as_str().unwrap_or(id);
    if let Some(entry) = entry.filter(|_| selectable) {
        let mut checked = s.items.contains(entry);
        if super::check(ui, &format!("modelsSelect-{id}"), &mut checked, name) && live(ui) {
            if checked {
                s.items.push(entry.clone());
            } else {
                s.items.retain(|x| x != entry);
            }
        }
    } else {
        ui.add(egui::Label::new(egui::RichText::new(name).font(Tokens::role(ui, TypeRole::BodyStrong)).color(t.text)).wrap());
    }
}
fn model_identity(ui: &mut egui::Ui, t: &Tokens, row: &Value, entry: Option<&Value>, s: &mut Consent, selectable: bool) {
    let amount = if entry.is_some_and(|e| e["action"] == "acceptThisSession") {
        Some(tr("No download").to_owned())
    } else {
        row["sizeBytes"].as_u64().filter(|n| *n > 0).map(size)
    };
    // At the normal fixed Settings width, keep the model identity and the
    // right-aligned status/size in distinct columns. Below that room, wrap
    // rather than pushing the status off-screen.
    if ui.available_width() >= 460.0 {
        let w = ui.available_width();
        ui.horizontal_top(|ui| {
            let right = 180.0_f32.min(w * 0.34);
            let left = (w - right - ui.spacing().item_spacing.x).max(1.0);
            ui.allocate_ui_with_layout(egui::vec2(left, 24.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(left);
                model_title(ui, t, row, entry, s, selectable);
            });
            ui.allocate_ui_with_layout(egui::vec2(right, 24.0), egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true), |ui| {
                ui.set_width(right);
                // RTL layout puts the byte count against the trailing edge.
                row_status(ui, t, row, amount, true);
            });
        });
    } else {
        model_title(ui, t, row, entry, s, selectable);
        ui.horizontal_wrapped(|ui| row_status(ui, t, row, amount, false));
    }
}
/// The fixed known offers have a short, material risk summary; the immutable
/// complete notice and source remain on this same page. Unknown descriptors
/// default to showing the full notice and provenance, never a guessed summary.
fn material_summary(id: &str, version: &str, licence: &str) -> Option<&'static str> {
    match (id, version, licence) {
        ("yunet-2023mar", "2023mar", "MIT") => Some("WIDER FACE training terms unsettled; detects faces, does not identify people."),
        ("rawnind-bayer-rawmakase", "4350000-ce76dbf", "CC-BY-4.0") => {
            Some("If redistributed: give credit, link the licence and note changes. No warranties.")
        }
        ("idealo-nima-mobilenetv1-aesthetic-keras216-canonical-v1", "canonical-v1", "Apache-2.0") => {
            Some("AVA and ImageNet training-data rights unverified. Session-only acceptance; enabling is separate.")
        }
        _ => None,
    }
}
fn offer_metadata(offer: &Value) -> String {
    let licence = offer["licence"]["name"].as_str().unwrap_or("");
    let host = offer["sourceUrl"]
        .as_str()
        .or_else(|| offer["sourceRepository"].as_str())
        .and_then(|x| x.strip_prefix("https://"))
        .and_then(|x| x.split('/').next())
        .unwrap_or("");
    [licence, host].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}
fn offer_terms(ui: &mut egui::Ui, t: &Tokens, row: &Value, entry: &Value, s: &Consent) -> Option<Action> {
    let id = row["id"].as_str().unwrap_or("");
    let offer = &entry["offer"];
    let version = offer["version"].as_str().unwrap_or("");
    // Visual-only disclosure state. Reopening/route ABA or a changed offer
    // version retires it; changing a selection does not collapse its terms.
    let disclosure_id = egui::Id::unique(("ai-model-terms", s.epoch, s.opening, id, version));
    let mut expanded = ui.data(|d| d.get_temp::<bool>(disclosure_id)).unwrap_or(false);
    let filtering = super::reading_for_filter(ui.ctx());
    let summary = material_summary(id, version, offer["licence"]["name"].as_str().unwrap_or(""));
    let summary_row = ui.vertical(|ui| {
        ui.horizontal_wrapped(|ui| {
            caption(ui, t.text_label, offer_metadata(offer));
            // Unknown offers must show their terms continuously, without
            // promising a collapse action that cannot actually collapse them.
            if summary.is_some() && button(ui, &format!("modelsTerms-{id}"), if expanded { "Hide terms & source" } else { "Terms & source" }, true) {
                expanded = !expanded;
                ui.data_mut(|d| d.insert_temp(disclosure_id, expanded));
                ui.ctx().request_repaint();
            }
        });
        if let Some(summary) = summary {
            caption(ui, t.caution, tr(summary));
        }
    });
    if live(ui) {
        crate::widgets::register(ui, format!("models:summary:{id}"), summary_row.response.rect);
    }
    // Also expose the full text when the Settings filter measures its pages.
    // Only the real, live pass can open a link.
    if !expanded && !filtering && summary.is_some() {
        return None;
    }
    let mut action = None;
    let terms = egui::Frame::new().fill(t.inset).corner_radius(4).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        if let Some(v) = offer["version"].as_str() {
            caption(ui, t.text_label, format!("{}: {v}", tr("Version")));
        }
        if let Some(notice) = offer["licence"]["notice"].as_str() {
            ui.label(notice);
        }
        if let Some(provenance) = row["provenance"].as_str().filter(|x| !x.is_empty()) {
            ui.label(provenance);
        }
        if entry["action"] == "acceptThisSession" {
            ui.label(tr("Accept the included model for this session; enabling is separate."));
            if let Some(path) = offer["sourcePath"].as_str() {
                ui.label(path);
            }
            if let Some(revision) = offer["sourceRevision"].as_str() {
                ui.label(revision);
            }
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(url) = offer["licence"]["url"].as_str()
                && let Some(a) = fixed_link(ui, &format!("link:modelsLicence-{id}"), "Licence", url)
            {
                action = Some(a);
            }
            let source = if entry["action"] == "acceptThisSession" { &offer["sourceRepository"] } else { &offer["sourceUrl"] };
            if let Some(url) = source.as_str()
                && let Some(a) = fixed_link(ui, &format!("link:modelsSource-{id}"), "Source", url)
            {
                action = Some(a);
            }
        });
    });
    if live(ui) {
        crate::widgets::register(ui, format!("models:termsBody:{id}"), terms.response.rect);
    }
    action
}
fn model_row(
    ui: &mut egui::Ui,
    t: &Tokens,
    row: &Value,
    entry: Option<&Value>,
    snap: &Value,
    s: &mut Consent,
    selectable: bool,
) -> (Option<Action>, egui::Rect) {
    let id = row["id"].as_str().unwrap_or("");
    let mut action = None;
    let version = entry.and_then(|e| e["offer"]["version"].as_str()).unwrap_or("");
    let content = ui.push_id(("model-select", s.epoch, s.opening, id, version), |ui| {
        ui.vertical(|ui| {
            // Row rhythm is intentionally tighter than the settings form's
            // default gap. Every interactive control retains its real height.
            ui.spacing_mut().item_spacing.y = 3.0;
            model_identity(ui, t, row, entry, s, selectable);
            if let Some(entry) = entry {
                if let Some(next) = offer_terms(ui, t, row, entry, s) {
                    action = Some(next);
                }
            } else if (row["versionMismatch"] == true
                || matches!(row["state"].as_str(), Some("unavailable" | "failed"))
                || matches!(row["kind"].as_str(), Some("optional" | "manual" | "gated")))
                && let Some(reason) = row["detail"].as_str().filter(|r| !r.is_empty())
            {
                caption(ui, t.text_label, reason);
            }
            if let Some(saved) =
                snap["rememberedApprovals"].as_array().into_iter().flatten().find(|r| r["id"].as_str() == Some(id) && r["recorded"] == true)
            {
                ui.horizontal_wrapped(|ui| {
                    caption(
                        ui,
                        t.text_label,
                        tr(if saved["retryRequired"] == true { "Approval saved · explicit retry required" } else { "Approval saved" }),
                    );
                    if selectable && button(ui, &format!("modelsForget-{id}"), "Forget approval", true) {
                        action = Some(Action::Forget(id.to_owned()));
                    }
                });
            }
            if id == "idealo-nima-mobilenetv1-aesthetic-keras216-canonical-v1" && snap["aesthetics"]["sessionAccepted"] == true {
                ui.horizontal_wrapped(|ui| {
                    caption(ui, t.text_label, tr("Terms accepted for this session"));
                    match snap["aesthetics"]["status"].as_str() {
                        Some("off" | "failed") if button(ui, "modelsEnableAesthetics", "Enable", true) => {
                            action = Some(Action::EnableAesthetics);
                        }
                        Some("loading" | "ready") if button(ui, "modelsDisableAesthetics", "Disable", true) => {
                            action = Some(Action::DisableAesthetics);
                        }
                        _ => {}
                    }
                });
            }
        })
    });
    if live(ui) {
        crate::widgets::register(ui, format!("models:row:{id}"), content.inner.response.rect);
    }
    (action, content.inner.response.rect)
}
struct ModelRowOptions {
    selectable: bool,
    sam_folder: bool,
    scroll_spacing: f32,
}
fn draw_rows(ui: &mut egui::Ui, t: &Tokens, snap: &Value, offers: &[Value], s: &mut Consent, options: ModelRowOptions) -> Option<Action> {
    let ModelRowOptions { selectable, sam_folder, scroll_spacing } = options;
    let mut action = None;
    let rows = snap["models"].as_array();
    for (index, (name, ids, detail)) in GROUPS.iter().enumerate() {
        if index != 0 {
            ui.separator();
        }
        // Keep the original registered section and the direct feature
        // route, but place Settings beside the heading instead of under a
        // long stack of technical text.
        let header = ui.horizontal_wrapped(|ui| {
            heading(ui, t, name);
            if let Some(detail) = detail
                && *detail != "sam"
                && super::known_tab(detail)
            {
                let detail_id = if *detail == "denoise" { "builtin" } else { ids[0] };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if button(ui, &format!("modelsDetails-{detail_id}"), "Settings…", true) {
                        action = Some(Action::Detail(detail));
                    }
                });
            }
        });
        let mut detector_bounds = None;
        for id in *ids {
            if let Some(row) = rows.into_iter().flatten().find(|m| m["id"].as_str() == Some(*id)) {
                let (next, bounds) = model_row(ui, t, row, offers.iter().find(|e| offer_id(e) == Some(*id)), snap, s, selectable);
                if *id == "yunet-2023mar" {
                    detector_bounds = Some(bounds);
                }
                if next.is_some() {
                    action = next;
                }
            }
        }
        // The explicit face route is separate from generic filter GOTO. Only
        // an actual detector row in a real pass can request its landing.
        // Same host-frame layout retries remain eligible; no later follow.
        if index == 0
            && live(ui)
            && super::face_landing_pending(ui.ctx())
            && let Some(detector) = detector_bounds.filter(|r| r.is_finite() && r.is_positive())
            && header.response.rect.is_finite()
            && header.response.rect.is_positive()
        {
            let bounds = header.response.rect.union(detector);
            let clip = ui.clip_rect();
            let fits = clip.is_finite()
                && clip.is_positive()
                && scroll_spacing.is_finite()
                && scroll_spacing >= 0.0
                && bounds.left() >= clip.left()
                && bounds.right() <= clip.right()
                && bounds.height() + 2.0 * scroll_spacing <= clip.height();
            let (target, align) = if fits {
                (bounds, None)
            } else {
                // The old top-aligned heading is the conservative fallback
                // when the complete translated section will not fit.
                (header.response.rect, Some(egui::Align::TOP))
            };
            ui.scroll_to_rect_animation(target, align, egui::style::ScrollAnimation::none());
            // If the current section already fits, still offer the next
            // host frame a chance to retire this ephemeral owner.
            ui.ctx().request_repaint();
        }
        if *detail == Some("sam")
            && let Some(next) = draw_sam_prereq(ui, snap, selectable, sam_folder)
        {
            action = Some(next);
        }
    }
    action
}
pub(super) fn dispatch(app: &mut LightcraftApp, ctx: &egui::Context, tab: &mut String, a: Action) {
    let result = match a {
        Action::Detail(id) => {
            retire_local(app);
            clear_review(ctx);
            *tab = id.into();
            app.ai_models_ui.dirty = true;
            ctx.request_repaint();
            return;
        }
        Action::SamFolder => app.run("app.openSamModelFolder", json!({})),
        Action::PrepareSam => prepare_sam(app),
        Action::PrepareCatalog(id) => prepare_catalog(app, &id),
        Action::CancelSam => app.run("segment.model.cancel", json!({})),
        Action::CancelCatalog => Ok(app.session.ai_models_cancel_catalog()),
        Action::AcceptRemote(serial) => accept_remote(app, serial),
        Action::DismissRemote(serial) => {
            if remote_current(app).is_some_and(|r| r.serial == serial) {
                retire_local(app);
            }
            Ok(Value::Null)
        }
        Action::Link(url) => {
            if let Err(e) = crate::links::open(app, &url) {
                app.toast_error(ctx, e);
            }
            return;
        }
        Action::Begin(request) => app.run("ai.models.approveSelected", request),
        Action::Forget(id) => app.run("ai.models.forgetApproval", json!({"id":id})),
        Action::DismissLocal(serial) => {
            if local_current(app).is_some_and(|r| r.serial == serial) {
                retire_local(app);
            }
            Ok(Value::Null)
        }
        Action::AcceptLocal(serial) => accept_local(app, serial),
        Action::EnableAesthetics => app.run("ai.models.enableAesthetics", json!({})),
        Action::DisableAesthetics => app.run("ai.models.disableAesthetics", json!({})),
        Action::Cancel => app.run("ai.models.cancel", json!({})),
    };
    app.ai_models_ui.dirty = true;
    if let Err(e) = result {
        app.toast_error(ctx, e);
    }
    ctx.request_repaint();
}

fn accept_local(app: &mut LightcraftApp, serial: u64) -> Result<Value, String> {
    let r = local_current(app).filter(|r| r.serial == serial && local_allowed(r)).cloned().ok_or("Choose the model file again to review it.")?;
    let snapshot = app.session.ai_models_snapshot();
    if busy(&snapshot["batch"]) || app.session.segmenter.download_status().running || snapshot["customSetup"]["running"] == true {
        return Err("Finish the current model setup before installing a local file.".into());
    }
    retire_local(app);
    match r.kind {
        LocalKind::Face => {
            let result =
                app.run("faces.models.install", json!({"path":r.path,"acceptedTerms":r.info["approvalTerms"],"acknowledged":true,"activate":false}));
            if result.is_ok() {
                app.caches.faces_epoch += 1;
            }
            result
        }
        LocalKind::Denoise => crate::panels::denoise::install_local_approved(app, &r.path, &r.info),
        LocalKind::Defringe => {
            let result = app.run("aiDefringe.models.install", json!({"path":r.path,"model":r.info,"acknowledged":true}));
            if result.is_ok() {
                crate::panels::aidefringe::local_install_finished(app);
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::material_summary;

    #[test]
    fn material_summary_requires_known_offer_version_and_licence() {
        assert!(material_summary("yunet-2023mar", "2023mar", "MIT").is_some());
        for (id, version, licence) in [
            ("yunet-2023mar", "new-version", "MIT"),
            ("yunet-2023mar", "2023mar", "Other"),
            ("unknown-model", "2023mar", "MIT"),
            ("rawnind-bayer-rawmakase", "4350000-ce76dbf", "Other"),
        ] {
            assert!(material_summary(id, version, licence).is_none(), "unknown terms must remain fully displayed");
        }
    }
}
