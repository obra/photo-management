//! Archive workspace. Inventory is captured off the UI thread; original-byte work is
//! never started by opening the workspace. Every operation is explicitly scoped and
//! actual unknown/unavailable states remain unknown, not a zero or a success.

use crate::{LightcraftApp, i18n::tr};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::{LightcraftApp, tr};
    use craft::ui::buttons::Button;
    use craft::ui::contract::{Props as _, Show as _};
    use lightcraft_engine::{ArchiveInventoryRequest, ArchiveStorageBy};
    use serde_json::{Value, json};
    use std::{path::PathBuf, sync::mpsc, time::Duration};

    #[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
    enum Tab {
        #[default]
        Overview,
        Drives,
        Health,
        Storage,
        Duplicates,
        Backups,
        Cleanup,
    }
    const TABS: [(Tab, &str, &str); 7] = [
        (Tab::Overview, "archive:overview", "Overview"),
        (Tab::Drives, "archive:drives", "Original locations"),
        (Tab::Health, "archive:health", "Health"),
        (Tab::Storage, "archive:storage", "Storage"),
        (Tab::Duplicates, "archive:duplicates", "Duplicates"),
        (Tab::Backups, "archive:backups", "Backups"),
        (Tab::Cleanup, "archive:cleanup", "Cleanup preview"),
    ];

    #[derive(Clone, Copy)]
    enum Slot {
        Health,
        Backup,
        Schedule,
        Earlier,
        Backups,
        Point,
        Pins,
        CleanupPrepare,
        CleanupReceipt,
    }
    #[derive(Clone, Copy)]
    enum JobKind {
        Drives,
        Storage,
        Duplicates,
        Pair,
        Cleanup,
    }

    enum Action {
        Inventory(ArchiveInventoryRequest, JobKind),
        Command(&'static str, Value, Slot),
    }

    struct Inventory {
        value: Value,
        revision: u64,
    }
    struct Job {
        generation: u64,
        revision: u64,
        kind: JobKind,
        result: mpsc::Receiver<Result<Value, String>>,
    }

    pub(crate) struct State {
        tab: Tab,
        generation: Option<u64>,
        job: Option<Job>,
        drives: Option<Inventory>,
        storage: Option<Inventory>,
        group: ArchiveStorageBy,
        candidate: String,
        metadata_paths: usize,
        health: Option<Value>,
        health_running: bool,
        health_scope_all: bool,
        health_confirm: bool,
        health_selected: Vec<u64>,
        duplicates: Option<Value>,
        pair_a: String,
        pair_b: String,
        pair_confirm: bool,
        pair: Option<Value>,
        directory: String,
        backup: Option<Value>,
        backup_running: bool,
        schedule: Option<Value>,
        interval_hours: u64,
        schedule_confirm: bool,
        earlier: Option<Value>,
        backups: Option<Value>,
        point: String,
        point_external: bool,
        point_result: Option<Value>,
        restore_receipt: Option<Value>,
        restore_confirm: bool,
        pins: Option<Value>,
        pin: String,
        pin_confirm: bool,
        cleanup: Option<Value>,
        prepared_cleanup: Option<Value>,
        cleanup_confirm: bool,
        receipts: Option<Value>,
        receipt_id: String,
        put_back_confirm: bool,
        pages: [usize; 6],
        error: Option<String>,
    }

    impl Default for State {
        fn default() -> Self {
            Self {
                tab: Tab::Overview,
                generation: None,
                job: None,
                drives: None,
                storage: None,
                group: ArchiveStorageBy::Volume,
                candidate: String::new(),
                metadata_paths: 100,
                health: None,
                health_running: false,
                health_scope_all: false,
                health_confirm: false,
                health_selected: Vec::new(),
                duplicates: None,
                pair_a: String::new(),
                pair_b: String::new(),
                pair_confirm: false,
                pair: None,
                directory: String::new(),
                backup: None,
                backup_running: false,
                schedule: None,
                interval_hours: 24,
                schedule_confirm: false,
                earlier: None,
                backups: None,
                point: String::new(),
                point_external: false,
                point_result: None,
                restore_receipt: None,
                restore_confirm: false,
                pins: None,
                pin: String::new(),
                pin_confirm: false,
                cleanup: None,
                prepared_cleanup: None,
                cleanup_confirm: false,
                receipts: None,
                receipt_id: String::new(),
                put_back_confirm: false,
                pages: [0; 6],
                error: None,
            }
        }
    }

    /// Only report a previously and explicitly inspected root snapshot for
    /// this exact library/catalog revision. In-window chrome starts no I/O.
    /// Offline is distinct from an unavailable/unknown root; no healthy or
    /// zero-offline claim is inferred from an omitted warning.
    pub(crate) fn toolbar_status(app: &LightcraftApp) -> Option<String> {
        let state = &app.archive_ui;
        let report = state.drives.as_ref()?;
        if state.generation != Some(app.session.library_generation())
            || report.revision != app.session.catalog.revision
            || report.value["inspected"] != true
        {
            return None;
        }
        let rows = report.value["volumes"].as_array()?;
        let offline = rows.iter().filter(|r| r["status"] == "offline").count();
        let unavailable = rows.iter().filter(|r| r["status"] == "unavailable").count();
        match (offline, unavailable) {
            (0, 0) => None,
            (n, 0) => Some(crate::i18n::tr_format!("{n} offline", n = n)),
            (0, n) => Some(crate::i18n::tr_format!("{n} unavailable", n = n)),
            (n, m) => Some(crate::i18n::tr_format!("{n} offline · {m} unavailable", n = n, m = m)),
        }
    }

    /// Archive inventory reports are not a measurement of image readability,
    /// availability of an original backup, or physical file identity. This
    /// model exposes only validated facts, never assumed zeroes.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    struct OverviewFacts {
        records: Option<u64>,
        recorded_paths: Option<u64>,
        locations: Option<u64>,
        roots: Option<RootFacts>,
        paths: Option<PathFacts>,
        stale: bool,
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    struct RootFacts {
        matching: u64,
        displaced: u64,
        unresolved: u64,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct PathFacts {
        total: u64,
        visited: u64,
        found: u64,
        missing: u64,
        unresolved: u64,
        unreadable: u64,
    }

    fn root_rows(report: &Value) -> Option<impl Iterator<Item = &Value> + Clone> {
        // Non-file records are intentionally not original locations. Do not
        // sum group path counts: the engine says groups can overlap.
        let rows = report["volumes"].as_array()?;
        for row in rows {
            if row["counts"]["distinctPaths"].as_u64()? > 0 {
                row["root"].as_str().filter(|root| !root.is_empty())?;
            }
        }
        Some(rows.iter().filter(|row| row["counts"]["distinctPaths"].as_u64().is_some_and(|n| n > 0)))
    }

    fn root_facts<'a>(report: &Value, rows: impl Iterator<Item = &'a Value>) -> Option<RootFacts> {
        if report["inspected"] != true {
            return None;
        }
        let mut facts = RootFacts::default();
        for row in rows {
            match row["status"].as_str()? {
                "online" => facts.matching += 1,
                "offline" | "remounted" => facts.displaced += 1,
                "unknown" | "unavailable" | "notChecked" => facts.unresolved += 1,
                _ => return None,
            }
        }
        Some(facts)
    }

    fn path_facts(report: &Value, recorded_paths: Option<u64>) -> Option<PathFacts> {
        let inspection = &report["metadataInspection"];
        if inspection["supported"] != true {
            return None;
        }
        let observed = &inspection["observed"];
        let facts = PathFacts {
            total: inspection["totalPaths"].as_u64()?,
            visited: observed["paths"].as_u64()?,
            found: observed["foundPaths"].as_u64()?,
            missing: observed["missingAtRecordedPath"].as_u64()?,
            unresolved: observed["unverifiedRoot"].as_u64()?,
            unreadable: observed["unreadable"].as_u64()?,
        };
        let sum = facts.found.checked_add(facts.missing)?.checked_add(facts.unresolved)?.checked_add(facts.unreadable)?;
        (recorded_paths == Some(facts.total)
            && facts.visited <= facts.total
            && sum == facts.visited
            && inspection["truncated"].as_bool()? == (facts.visited < facts.total))
            .then_some(facts)
    }

    fn overview_facts(state: &State, generation: u64, revision: u64) -> OverviewFacts {
        let mut facts = OverviewFacts::default();
        if state.generation != Some(generation) {
            return facts;
        }
        facts.stale = [&state.drives, &state.storage].iter().any(|r| r.as_ref().is_some_and(|r| r.revision != revision));
        if let Some(report) = state.storage.as_ref().filter(|r| r.revision == revision) {
            facts.records = report.value["total"]["photos"].as_u64();
            facts.recorded_paths = report.value["total"]["distinctPaths"].as_u64();
            if facts.records.zip(facts.recorded_paths).is_some_and(|(records, paths)| paths > records) {
                facts.records = None;
                facts.recorded_paths = None;
            }
            facts.paths = path_facts(&report.value, facts.recorded_paths);
        }
        if let Some(report) = state.drives.as_ref().filter(|r| r.revision == revision)
            && let Some(rows) = root_rows(&report.value)
        {
            facts.locations = Some(rows.clone().count() as u64);
            facts.roots = root_facts(&report.value, rows);
        }
        facts
    }

    /// A previously listed local point is not an independently verified backup.
    /// An explicitly completed catalog backup is distinct from one of originals.
    #[derive(Debug, PartialEq, Eq)]
    enum CatalogPoint<'a> {
        Unassessed,
        Earlier(i64),
        Backup(&'a str, u64),
    }

    fn overview_backup(state: &State, generation: u64) -> CatalogPoint<'_> {
        if state.generation != Some(generation) {
            return CatalogPoint::Unassessed;
        }
        if let Some(backup) = state.backup.as_ref().map(|v| &v["backup"])
            && let (Some(point), Some(records)) = (backup["point"].as_str().filter(|v| !v.is_empty()), backup["photos"].as_u64())
        {
            return CatalogPoint::Backup(point, records);
        }
        state
            .earlier
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|v| v["missing"].as_u64() == Some(0) && v["name"].as_str().is_some_and(|name| !name.is_empty()))
            .filter_map(|v| v["at"].as_i64())
            .filter(|&at| chrono::DateTime::from_timestamp(at, 0).is_some())
            .max()
            .map_or(CatalogPoint::Unassessed, CatalogPoint::Earlier)
    }

    fn measuring(ui: &egui::Ui) -> bool {
        ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx())
    }
    fn register(ui: &egui::Ui, id: &str, response: &egui::Response) {
        if !measuring(ui) {
            crate::widgets::register_response(id, response.rect, response);
        }
    }
    fn button(ui: &mut egui::Ui, id: &str, label: &str, enabled: bool) -> bool {
        let shown =
            ui.add_enabled_ui(enabled, |ui| Button::new(tr(label).to_owned()).id_salt(id).variant(craft::theme::Variant::SECONDARY).show(ui)).inner;
        register(ui, id, &shown.response);
        enabled && !measuring(ui) && shown.clicked()
    }
    fn tab_button(ui: &mut egui::Ui, id: &str, label: &str, selected: bool) -> bool {
        let shown = Button::new(tr(label).to_owned())
            .id_salt(id)
            .variant(if selected { craft::theme::Variant::PRIMARY } else { craft::theme::Variant::SECONDARY })
            .show(ui);
        register(ui, id, &shown.response);
        !measuring(ui) && shown.clicked()
    }
    /// The archive's Paper reference intentionally has white raised cards
    /// and nav against a nearly neutral canvas. Keep this local to Archive
    /// and leave host high-contrast and alternate themes authoritative.
    fn archive_normal_paper(ctx: &egui::Context) -> bool {
        crate::theme::current(ctx) == Some(crate::theme::ThemeKind::Paper)
            && !craft::ui::style::StyleCx::with_root(ctx, |cx| cx.contrast() == craft::theme::Contrast::High)
    }

    fn archive_card_surface(ctx: &egui::Context) -> egui::Color32 {
        if archive_normal_paper(ctx) { egui::Color32::WHITE } else { crate::theme::ShellPalette::current(ctx).field }
    }

    fn archive_canvas_surface(ctx: &egui::Context) -> egui::Color32 {
        if archive_normal_paper(ctx) { egui::Color32::from_rgb(247, 247, 243) } else { crate::theme::ShellPalette::current(ctx).background }
    }

    fn archive_reference_spacing(ui: &egui::Ui) -> bool {
        ui.available_width() >= 960.0 && ui.ctx().content_rect().height() >= 800.0
    }

    fn archive_section_look(tokens: &craft::theme::Tokens) -> craft::theme::VariantLook {
        craft::theme::Variant::GHOST.resolve(tokens).radius(craft::theme::RadiusStep::Control)
    }

    fn archive_action_look(tokens: &craft::theme::Tokens) -> craft::theme::VariantLook {
        use craft::theme::{RadiusStep, States, Variant};
        let c = &tokens.color;
        let mut look = Variant::SECONDARY.resolve(tokens).radius(RadiusStep::Control).edge(States::new(
            c.line.divider,
            c.line.control_edge,
            c.line.control_edge,
            c.line.divider,
        ));
        look.fill = States::new(c.surface.sunken, c.state.hover, c.state.pressed, c.state.disabled_fill);
        look
    }

    fn archive_primary_look(tokens: &craft::theme::Tokens) -> craft::theme::VariantLook {
        craft::theme::Variant::PRIMARY.resolve(tokens).radius(craft::theme::RadiusStep::Control)
    }

    fn archive_paper_action_look(tokens: &craft::theme::Tokens) -> craft::theme::VariantLook {
        let mut look = archive_action_look(tokens);
        look.fill.rest = craft::theme::Rgba::rgb(236, 237, 231);
        look
    }

    fn archive_paper_primary_look(tokens: &craft::theme::Tokens) -> craft::theme::VariantLook {
        use craft::theme::{Rgba, States};
        let mut look = archive_primary_look(tokens);
        let palette = crate::theme::ShellPalette::for_kind(crate::theme::ThemeKind::Paper);
        look.fill = States::new(Rgba::from(palette.accent), Rgba::from(palette.active), Rgba::from(palette.focus), look.fill.disabled);
        look
    }

    const ARCHIVE_PAPER_PRIMARY_LOOK: craft::theme::Variant =
        craft::theme::Variant::Custom(craft::theme::CustomVariant::new::<craft::ui::buttons::button::ButtonStyleKey>(
            "teststrip.archive-paper-primary",
            archive_paper_primary_look,
        ));
    const ARCHIVE_PAPER_ACTION_LOOK: craft::theme::Variant =
        craft::theme::Variant::Custom(craft::theme::CustomVariant::new::<craft::ui::buttons::button::ButtonStyleKey>(
            "teststrip.archive-paper-action",
            archive_paper_action_look,
        ));

    const ARCHIVE_PRIMARY_LOOK: craft::theme::Variant = craft::theme::Variant::Custom(craft::theme::CustomVariant::new::<
        craft::ui::buttons::button::ButtonStyleKey,
    >("teststrip.archive-primary", archive_primary_look));
    const ARCHIVE_SECTION_LOOK: craft::theme::Variant = craft::theme::Variant::Custom(craft::theme::CustomVariant::new::<
        craft::ui::buttons::button::ButtonStyleKey,
    >("teststrip.archive-section", archive_section_look));
    const ARCHIVE_ACTION_LOOK: craft::theme::Variant = craft::theme::Variant::Custom(craft::theme::CustomVariant::new::<
        craft::ui::buttons::button::ButtonStyleKey,
    >("teststrip.archive-action", archive_action_look));

    fn overview_action_variant(ctx: &egui::Context, primary: bool) -> craft::theme::Variant {
        match (archive_normal_paper(ctx), primary) {
            (true, true) => ARCHIVE_PAPER_PRIMARY_LOOK,
            (true, false) => ARCHIVE_PAPER_ACTION_LOOK,
            (false, true) => ARCHIVE_PRIMARY_LOOK,
            (false, false) => ARCHIVE_ACTION_LOOK,
        }
    }

    fn overview_action(ui: &mut egui::Ui, id: &str, label: &str, enabled: bool, min_width: f32, height: f32, primary: bool) -> bool {
        let t = crate::theme::Tokens::get(ui.ctx());
        let palette = crate::theme::ShellPalette::current(ui.ctx());
        let ink = if primary && enabled && ui.is_enabled() {
            palette.on_accent
        } else if enabled && ui.is_enabled() {
            palette.text
        } else {
            palette.muted
        };
        let caption = tr(label);
        let width = (ui.painter().layout_no_wrap(caption.to_owned(), t.font(14.0), ink).size().x + 28.0).max(min_width);
        // On a translated or compact page let the established natural-size,
        // wrapped control remain in flow, rather than truncating its action.
        if width > ui.available_width() + 1.0 {
            return button(ui, id, label, enabled);
        }
        let (_, rect) = ui.allocate_space(egui::vec2(width.min(ui.available_width()), height));
        let shown = Button::new(caption.to_owned())
            .id_salt(id)
            .enabled(enabled)
            .tooltip(caption.to_owned())
            .painted("")
            .variant(overview_action_variant(ui.ctx(), primary && enabled))
            .show_at(ui, rect);
        register(ui, id, &shown.response);
        if !measuring(ui) {
            ui.painter().text(shown.response.rect.center(), egui::Align2::CENTER_CENTER, caption, t.font(14.0), ink);
        }
        enabled && !measuring(ui) && shown.clicked()
    }

    fn section_button(ui: &mut egui::Ui, id: &str, label: &str, selected: bool) -> bool {
        let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), 36.0));
        let palette = crate::theme::ShellPalette::current(ui.ctx());
        let mut button =
            Button::new(tr(label).to_owned()).id_salt(id).selected(selected).tooltip(tr(label).to_owned()).painted("").variant(ARCHIVE_SECTION_LOOK);
        if selected && !craft::ui::style::StyleCx::with_root(ui.ctx(), |cx| cx.contrast() == craft::theme::Contrast::High) {
            let selected = if archive_normal_paper(ui.ctx()) { egui::Color32::from_rgb(227, 238, 232) } else { palette.selected };
            button = button.tint(craft::theme::Rgba::from(selected));
        }
        let shown = button.show_at(ui, rect);
        register(ui, id, &shown.response);
        if !measuring(ui) {
            let r = shown.response.rect;
            let ink = if selected { palette.active } else { palette.text };
            let text =
                crate::widgets::one_line(ui.painter(), tr(label), crate::theme::Tokens::get(ui.ctx()).font(14.0), ink, (r.width() - 20.0).max(0.0));
            ui.painter().galley(egui::pos2(r.left() + 10.0, r.center().y - text.size().y * 0.5), text, ink);
        }
        !measuring(ui) && shown.clicked()
    }
    fn entry(ui: &mut egui::Ui, id: &str, label: &str, value: &mut String) -> bool {
        let field = |ui: &mut egui::Ui| {
            let name = ui.add(egui::Label::new(tr(label)).wrap());
            let width = ui.available_width().clamp(1.0, 320.0);
            let response =
                ui.add_sized([width, ui.spacing().interact_size.y], egui::TextEdit::singleline(value).id(egui::Id::unique(id))).labelled_by(name.id);
            register(ui, id, &response);
            response.changed() && !measuring(ui)
        };
        // Keep the full path editor visible even when a scaled small viewport
        // cannot fit the long accessible label and field on one line.
        if ui.available_width() < 600.0 { ui.vertical(field).inner } else { ui.horizontal(field).inner }
    }
    fn check(ui: &mut egui::Ui, id: &str, label: &str, value: &mut bool) -> bool {
        let response = ui.checkbox(value, tr(label));
        register(ui, id, &response);
        response.changed() && !measuring(ui)
    }
    fn number(v: &Value, key: &str) -> String {
        v.get(key).and_then(Value::as_u64).map_or_else(|| tr("Unknown").to_owned(), |n| n.to_string())
    }
    fn bytes(v: &Value, key: &str) -> String {
        let Some(n) = v.get(key).and_then(Value::as_u64) else { return tr("Unknown").to_owned() };
        if n >= 1 << 30 {
            format!("{:.2} GiB", n as f64 / (1u64 << 30) as f64)
        } else if n >= 1 << 20 {
            format!("{:.1} MiB", n as f64 / (1u64 << 20) as f64)
        } else if n >= 1 << 10 {
            format!("{:.1} KiB", n as f64 / 1024.0)
        } else {
            format!("{n} B")
        }
    }
    fn text(v: &Value, key: &str) -> String {
        v.get(key).and_then(Value::as_str).map_or_else(|| tr("Unknown").to_owned(), str::to_owned)
    }
    fn instant(v: &Value, key: &str) -> String {
        v.get(key)
            .and_then(Value::as_i64)
            .and_then(|n| chrono::DateTime::from_timestamp(n, 0))
            .map_or_else(|| tr("Unknown").into(), |t| t.format("%Y-%m-%d %H:%M UTC").to_string())
    }
    fn warning_label(w: &str) -> &str {
        match w {
            "lastCopyUnknown" => tr("Last copy not verified"),
            "physicalIdentityUnverified" => tr("Physical file identity not verified"),
            "cleanupExecutionNotAvailable" => tr("Cleanup execution is unavailable"),
            "cleanupPreparationRequired" => tr("Physical preparation is required before cleanup"),
            "otherCatalogReferences" => tr("Other catalog records reference this path"),
            "unselectedCompanions" => tr("Unselected RAW/JPEG companions"),
            "onlyKnownCatalogPathForNamedPerson" => tr("Only known catalog path for a named person"),
            "rated" => tr("Rated photo"),
            "edited" => tr("Edited photo"),
            "notAllReferencesRejected" => tr("Some references are not rejected"),
            "rootIdentityUnknown" => tr("Drive identity unknown"),
            "conflictingRecordedSizes" => tr("Conflicting catalog file lengths"),
            _ => w,
        }
    }
    fn drive_status(status: &str) -> &str {
        match status {
            "online" => tr("Expected drive online"),
            "offline" => tr("Different drive at recorded root"),
            "remounted" => tr("Matching drive at a candidate root"),
            "unavailable" => tr("Unavailable: drive, folder or access unresolved"),
            "notChecked" => tr("Not checked"),
            _ => tr("Unknown identity"),
        }
    }
    fn outcome_label(outcome: &str) -> &str {
        match outcome {
            "matched" => tr("Matched stored baseline"),
            "unbaselined" => tr("No trusted baseline"),
            "digestMismatchSameRecordedTime" => tr("Checksum mismatch at recorded time"),
            "digestMismatchUnknownTime" => tr("Checksum mismatch; time unknown"),
            "changed" => tr("File changed"),
            "missingAtRecordedPath" => tr("Missing at verified recorded path"),
            "unverifiedRoot" => tr("Drive identity unavailable"),
            "unreadable" => tr("Unreadable"),
            "budgetRefusal" => tr("Too large for this batch"),
            "staleCatalogFact" => tr("Catalog changed while reading"),
            _ => outcome,
        }
    }
    fn counts(ui: &mut egui::Ui, v: &Value) {
        ui.label(format!(
            "{} {} · {} {} · {} {}",
            number(v, "photos"),
            tr("photos"),
            number(v, "virtualCopies"),
            tr("virtual copies"),
            number(v, "distinctPaths"),
            tr("distinct recorded paths")
        ));
        ui.label(format!(
            "{}: {} · {}: {}",
            tr("Recorded path bytes"),
            bytes(v, "recordedPathBytes"),
            tr("Logical entry bytes"),
            bytes(v, "logicalBytes")
        ));
        ui.small(format!(
            "{}: {} · {}: {}",
            tr("Unknown lengths"),
            number(v, "unknownSizePaths"),
            tr("Recently deleted records"),
            number(v, "recentlyDeleted")
        ));
    }
    fn page(ui: &mut egui::Ui, id: &str, total: usize, at: &mut usize) -> std::ops::Range<usize> {
        const PER: usize = 40;
        let last = total.saturating_sub(1) / PER;
        *at = (*at).min(last);
        ui.horizontal(|ui| {
            if button(ui, &format!("{id}:previous"), "Previous page", *at > 0) {
                *at = at.saturating_sub(1);
            }
            let start = *at * PER;
            ui.label(format!("{}–{} / {total}", if total == 0 { 0 } else { start + 1 }, (start + PER).min(total)));
            if button(ui, &format!("{id}:next"), "Next page", *at < last) {
                *at += 1;
            }
        });
        let start = *at * PER;
        start..(start + PER).min(total)
    }
    fn stale(ui: &mut egui::Ui, report: &Inventory, revision: u64) {
        if report.revision != revision {
            ui.label(tr("Catalog changed since this report. Refresh for current counts."));
        }
    }

    impl State {
        fn follow(&mut self, generation: u64) {
            if self.generation != Some(generation) {
                let job = self.job.take();
                *self = Self::default();
                self.job = job;
                self.generation = Some(generation);
            }
        }
        fn poll_inventory(&mut self, app: &LightcraftApp, ctx: &egui::Context) {
            let Some(job) = self.job.take() else {
                return;
            };
            match job.result.try_recv() {
                Ok(Ok(value)) if job.generation == app.session.library_generation() => match job.kind {
                    JobKind::Drives => self.drives = Some(Inventory { value, revision: job.revision }),
                    JobKind::Storage => {
                        if serde_json::to_value(self.group).is_ok_and(|g| g == value["by"]) {
                            self.storage = Some(Inventory { value, revision: job.revision });
                        }
                    }
                    JobKind::Duplicates | JobKind::Pair | JobKind::Cleanup if job.revision != app.session.catalog.revision => {
                        self.error = Some(tr("Catalog changed while the report was prepared. Request it again.").into())
                    }
                    JobKind::Duplicates => self.duplicates = Some(value),
                    JobKind::Pair => {
                        self.pair = Some(value);
                        self.pair_confirm = false;
                    }
                    JobKind::Cleanup => {
                        self.cleanup = Some(value);
                        self.prepared_cleanup = None;
                        self.cleanup_confirm = false;
                    }
                },
                Ok(Err(error)) if job.generation == app.session.library_generation() => self.error = Some(error),
                Ok(_) => {}
                Err(mpsc::TryRecvError::Empty) => {
                    self.job = Some(job);
                    ctx.request_repaint_after(Duration::from_millis(250));
                }
                Err(mpsc::TryRecvError::Disconnected) => self.error = Some(tr("Archive inventory reader stopped").into()),
            }
        }
        fn inventory(&mut self, app: &LightcraftApp, ctx: &egui::Context, request: ArchiveInventoryRequest, kind: JobKind) {
            if self.job.is_some() {
                return;
            }
            match app.session.archive_inventory_job(request) {
                Ok(read) => {
                    let (tx, rx) = mpsc::channel();
                    let repaint = ctx.clone();
                    let generation = app.session.library_generation();
                    let revision = app.session.catalog.revision;
                    match std::thread::Builder::new().name("archive-window-inventory".into()).spawn(move || {
                        let result = read();
                        let _ = tx.send(result);
                        repaint.request_repaint();
                    }) {
                        Ok(_) => {
                            self.job = Some(Job { generation, revision, kind, result: rx });
                            ctx.request_repaint_after(Duration::from_millis(250));
                        }
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        fn command_result(&mut self, slot: Slot, command: &str, params: &Value, result: Value) {
            match slot {
                Slot::Health => {
                    self.health_running =
                        if params["action"] == "cancel" { self.health_running } else { result["running"].as_bool().unwrap_or(false) };
                    if params["action"] == "start" {
                        self.health = Some(json!({"checkpoint":result,"running":false}));
                        self.health_confirm = false;
                    } else if result.get("checkpoint").is_some() {
                        self.health = Some(result);
                    } else if (self.health_running || result["cancelled"] == true)
                        && let Some(health) = &mut self.health
                    {
                        health["running"] = json!(self.health_running);
                        health["cancelled"] = result["cancelled"].clone();
                    }
                }
                Slot::Backup => {
                    self.backup_running = result["running"].as_bool().unwrap_or(false);
                    self.backup = Some(result);
                }
                Slot::Schedule => {
                    self.schedule = Some(result);
                    self.schedule_confirm = false;
                }
                Slot::Earlier => self.earlier = Some(result),
                Slot::Backups => self.backups = Some(result),
                Slot::Point => {
                    self.point_result = Some(result);
                    if command.starts_with("library.restore") {
                        self.restore_confirm = false;
                        self.earlier = None;
                        self.backups = None;
                    }
                }
                Slot::Pins => {
                    if command == "library.releaseBackupPin" {
                        self.pins = None;
                        self.pin.clear();
                        self.pin_confirm = false;
                    } else {
                        self.pins = Some(result);
                    }
                }
                Slot::CleanupPrepare => {
                    self.prepared_cleanup = Some(result);
                    self.cleanup_confirm = false;
                }
                Slot::CleanupReceipt => {
                    if command == "archive.receipts" {
                        self.receipts = Some(result);
                    } else {
                        self.receipt_id = result["receipt"].as_str().unwrap_or_default().to_owned();
                        self.receipts = Some(json!({"receipts":[result]}));
                        self.prepared_cleanup = None;
                        self.cleanup_confirm = false;
                        self.put_back_confirm = false;
                    }
                }
            }
        }
        fn command(&mut self, app: &mut LightcraftApp, id: &'static str, params: Value, slot: Slot) {
            self.error = None;
            if id == "archive.cleanup" {
                self.cleanup_confirm = false;
            }
            if id == "archive.putBack" {
                self.put_back_confirm = false;
            }
            if matches!(id, "library.previewPoint" | "library.verifyBackup") {
                self.point_result = None;
                self.restore_confirm = false;
            }
            // A new review or restore attempt replaces the meaning of the
            // result area, even if it fails before changing the generation.
            if matches!(id, "library.previewPoint" | "library.verifyBackup" | "library.restorePoint" | "library.restoreBackup") {
                self.restore_receipt = None;
            }
            match app.run(id, params.clone()) {
                Ok(result) if matches!(id, "library.restoreBackup" | "library.restorePoint") => {
                    // A successful restore opens a new library generation. Drop
                    // old reports, selected point and capabilities immediately,
                    // but bind this informational receipt to the new generation.
                    self.generation = None;
                    self.follow(app.session.library_generation());
                    self.tab = Tab::Backups;
                    self.restore_receipt = Some(result);
                }
                Ok(result) => self.command_result(slot, id, &params, result),
                Err(e) => {
                    self.error = Some(e);
                    if matches!(slot, Slot::Health) {
                        self.health_running = false;
                    }
                    if matches!(slot, Slot::Backup) {
                        self.backup_running = false;
                    }
                }
            }
        }
        fn drives(&mut self, ui: &mut egui::Ui, revision: u64) -> Option<Action> {
            ui.heading(tr("Drive roots and identity"));
            ui.label(tr("A recorded drive identity is not proof that its files still exist. A remount hint never changes paths."));
            let mut action = None;
            if button(ui, "archive:refreshDrives", "Refresh catalog drive roots", self.job.is_none()) {
                action = Some(Action::Inventory(ArchiveInventoryRequest::Volumes { inspect: false, candidates: vec![] }, JobKind::Drives));
            }
            entry(ui, "archive:candidateRoot", "Optional remount candidate folder (absolute)", &mut self.candidate);
            if button(ui, "archive:inspectDrives", "Check recorded drive identities", self.job.is_none()) {
                let candidates = if self.candidate.trim().is_empty() { vec![] } else { vec![PathBuf::from(self.candidate.trim())] };
                action = Some(Action::Inventory(ArchiveInventoryRequest::Volumes { inspect: true, candidates }, JobKind::Drives));
            }
            if let Some(report) = &self.drives {
                stale(ui, report, revision);
                let rows = report.value["volumes"].as_array().map(Vec::as_slice).unwrap_or_default();
                for row in &rows[page(ui, "archive:drivesPage", rows.len(), &mut self.pages[0])] {
                    ui.separator();
                    ui.strong(text(row, "root"));
                    ui.label(drive_status(row["status"].as_str().unwrap_or_default()));
                    ui.small(format!("{}: {}", tr("Volume identity"), text(row, "volumeId")));
                    counts(ui, &row["counts"]);
                    for p in row["remountCandidates"].as_array().into_iter().flatten() {
                        ui.label(format!("{}: {}", tr("Candidate"), p.as_str().unwrap_or_default()));
                    }
                }
            } else {
                ui.label(tr("Refresh to see catalog drive roots. No drive probe has run."));
            }
            action
        }
        fn storage(&mut self, ui: &mut egui::Ui, revision: u64) -> Option<Action> {
            ui.heading(tr("Catalog storage accounting"));
            ui.label(tr("Recorded lengths are not exclusive physical allocation or reclaimable space."));
            ui.horizontal_wrapped(|ui| {
                for (group, id, label) in [
                    (ArchiveStorageBy::Volume, "archive:groupVolume", "Volume"),
                    (ArchiveStorageBy::Folder, "archive:groupFolder", "Folder"),
                    (ArchiveStorageBy::Kind, "archive:groupKind", "File kind"),
                    (ArchiveStorageBy::Flag, "archive:groupFlag", "Decision"),
                ] {
                    if tab_button(ui, id, label, self.group == group) {
                        self.group = group;
                        self.storage = None;
                    }
                }
            });
            let mut action = None;
            if button(ui, "archive:refreshStorage", "Refresh recorded storage", self.job.is_none()) {
                action = Some(Action::Inventory(ArchiveInventoryRequest::Storage { by: self.group, inspect_paths: None }, JobKind::Storage));
            }
            ui.horizontal(|ui| {
                ui.label(tr("Maximum paths to inspect"));
                let r = ui.add(egui::DragValue::new(&mut self.metadata_paths).range(1..=1000));
                register(ui, "archive:metadataLimit", &r);
            });
            if button(ui, "archive:inspectStorage", "Inspect bounded file metadata", self.job.is_none()) {
                action = Some(Action::Inventory(
                    ArchiveInventoryRequest::Storage { by: self.group, inspect_paths: Some(self.metadata_paths) },
                    JobKind::Storage,
                ));
            }
            if let Some(report) = &self.storage {
                stale(ui, report, revision);
                ui.strong(tr("All recorded paths"));
                counts(ui, &report.value["total"]);
                ui.label(format!(
                    "{}: {} · {}: {}",
                    tr("Exclusive physical bytes"),
                    bytes(&report.value, "physicalBytes"),
                    tr("Reclaimable bytes"),
                    bytes(&report.value, "reclaimableBytes")
                ));
                let metadata = &report.value["metadataInspection"];
                if !metadata.is_null() {
                    ui.separator();
                    ui.strong(tr("Bounded metadata inspection"));
                    if metadata["supported"] == true {
                        let o = &metadata["observed"];
                        ui.label(format!("{}: {} of {}", tr("Paths visited"), number(o, "paths"), number(metadata, "totalPaths")));
                        ui.label(format!(
                            "{}: {} · {}: {} · {}: {}",
                            tr("Found"),
                            number(o, "foundPaths"),
                            tr("Missing at recorded path"),
                            number(o, "missingAtRecordedPath"),
                            tr("Unverified root"),
                            number(o, "unverifiedRoot")
                        ));
                        ui.label(format!(
                            "{}: {} · {}: {}",
                            tr("Filesystem-reported allocated bytes"),
                            bytes(o, "reportedAllocatedBytes"),
                            tr("Distinct observed inodes"),
                            number(o, "uniqueInodes")
                        ));
                        if metadata["truncated"] == true {
                            ui.small(tr("Partial inspection; not a whole-drive total."));
                        }
                    } else {
                        ui.label(tr("Metadata allocation inspection is unavailable on this platform."));
                    }
                }
                let rows = report.value["groups"].as_array().map(Vec::as_slice).unwrap_or_default();
                for row in &rows[page(ui, "archive:storagePage", rows.len(), &mut self.pages[1])] {
                    ui.separator();
                    ui.strong(text(row, "key"));
                    counts(ui, &row["counts"]);
                }
            } else {
                ui.label(tr("Refresh to calculate recorded storage."));
            }
            action
        }
        fn health(&mut self, ui: &mut egui::Ui, selected: &[u64]) -> Option<Action> {
            ui.heading(tr("File integrity checkpoint"));
            ui.label(tr(
                "Explicit full-file reads compare the existing noncryptographic catalog checksum. No cryptographic manifest or automatic scan.",
            ));
            let mut action = None;
            if button(ui, "archive:healthRefresh", "Refresh verification state", true) {
                action = Some(Action::Command("archive.verify", json!({"action":"state"}), Slot::Health));
            }
            if self.health_selected != selected {
                self.health_selected = selected.to_vec();
                self.health_confirm = false;
            }
            if check(ui, "archive:scopeAll", "Scope: all library photos (otherwise current selection)", &mut self.health_scope_all) {
                self.health_confirm = false;
            }
            ui.label(format!("{}: {}", tr("Selected photos"), selected.len()));
            check(ui, "archive:verifyConfirm", "I authorize reading original bytes in this scope", &mut self.health_confirm);
            let eligible = !self.health_running && self.health_confirm && (self.health_scope_all || !selected.is_empty());
            if button(ui, "archive:startVerify", "Start new verification scope", eligible) {
                let scope = if self.health_scope_all { json!("all") } else { json!(selected) };
                action = Some(Action::Command("archive.verify", json!({"action":"start","scope":scope,"confirm":true}), Slot::Health));
            }
            let checkpoint = self.health.as_ref().map(|v| &v["checkpoint"]);
            let can_pump = checkpoint.is_some_and(|c| !c.is_null() && c["complete"] != true) && !self.health_running && self.job.is_none();
            if button(ui, "archive:verifyBatch", "Read next bounded batch", can_pump) {
                action = Some(Action::Command(
                    "archive.verify",
                    json!({"action":"pump","confirm":true,"maxFiles":64,"maxBytes":67108864,"waitMs":0}),
                    Slot::Health,
                ));
            }
            if button(ui, "archive:cancelVerify", "Cancel current reader", self.health_running) {
                action = Some(Action::Command("archive.verify", json!({"action":"cancel"}), Slot::Health));
            }
            if self.health_running {
                ui.spinner();
                ui.label(tr("Reading one batch; completed rows are published after the read."));
            }
            if let Some(cp) = checkpoint.filter(|v| !v.is_null()) {
                ui.separator();
                ui.label(format!("{}: {} · {}: {}", tr("Observations"), number(cp, "checked"), tr("Scope cursor"), number(cp, "after")));
                ui.label(if cp["complete"] == true { tr("Scope complete (refusals are not successes)") } else { tr("Scope has pending work") });
                if let Some(outcomes) = cp["outcomes"].as_object() {
                    for (name, n) in outcomes {
                        ui.label(format!("{}: {}", outcome_label(name), n));
                    }
                }
                if let Some(rows) = self.health.as_ref().and_then(|v| v["observations"].as_array()) {
                    ui.separator();
                    ui.strong(tr("Latest completed batch"));
                    for row in rows {
                        ui.label(format!("{} · {}", text(&row["fact"], "path"), outcome_label(row["outcome"].as_str().unwrap_or_default())));
                    }
                }
            } else {
                ui.label(tr("No active verification checkpoint loaded."));
            }
            action
        }
        fn duplicates(&mut self, ui: &mut egui::Ui) -> Option<Action> {
            ui.heading(tr("Duplicate candidates"));
            ui.label(tr("Historical matching checksums are only candidates. Distinct file identities and fresh full byte equality must be established before any recommendation."));
            let mut action = None;
            if button(ui, "archive:findDuplicates", "Find historical checksum candidates", self.job.is_none()) {
                action = Some(Action::Inventory(ArchiveInventoryRequest::DuplicateCandidates, JobKind::Duplicates));
            }
            if let Some(report) = &self.duplicates {
                let groups = report["candidates"].as_array().map(Vec::as_slice).unwrap_or_default();
                ui.label(format!("{}: {}", tr("Unconfirmed candidate groups"), groups.len()));
                for group in &groups[page(ui, "archive:duplicatesPage", groups.len(), &mut self.pages[2])] {
                    ui.separator();
                    ui.strong(tr("Unconfirmed checksum candidate"));
                    if let Some(paths) = group["paths"].as_object() {
                        ui.small(format!("{}: {}", tr("Candidate paths"), paths.len()));
                        for (path, id) in paths.iter().take(100) {
                            ui.label(format!("#{id} · {path}"));
                        }
                        if paths.len() > 100 {
                            ui.small(tr("Showing first 100 paths in this group. Full candidate report remains available from archive.duplicates."));
                        }
                    }
                }
            }
            ui.separator();
            ui.label(tr("Optional exact pair comparison reads both originals in full, up to 128 MiB combined. Aliases and stale files are refused."));
            if entry(ui, "archive:pairA", "First photo ID", &mut self.pair_a) | entry(ui, "archive:pairB", "Second photo ID", &mut self.pair_b) {
                self.pair_confirm = false;
                self.pair = None;
            }
            check(ui, "archive:pairConfirm", "I authorize reading both selected originals", &mut self.pair_confirm);
            let ids = self.pair_a.trim().parse::<u64>().ok().zip(self.pair_b.trim().parse::<u64>().ok()).filter(|(a, b)| a != b && *a > 0 && *b > 0);
            if button(
                ui,
                "archive:comparePair",
                "Compare exact bytes",
                self.pair_confirm && ids.is_some() && self.job.is_none() && !self.health_running,
            ) && let Some((a, b)) = ids
            {
                action = Some(Action::Inventory(
                    ArchiveInventoryRequest::ComparePair {
                        ids: [lightcraft_catalog::PhotoId(a), lightcraft_catalog::PhotoId(b)],
                        max_bytes: 128 << 20,
                    },
                    JobKind::Pair,
                ));
                self.pair_confirm = false;
            }
            if let Some(result) = &self.pair {
                ui.label(if result["confirmed"] == true {
                    tr("Distinct files matched byte-for-byte at the time of reading. This is not deletion permission.")
                } else {
                    tr("No confirmed byte-equal pair.")
                });
            }
            ui.small(tr("Picture-similarity duplicates are not yet qualified."));
            action
        }
        fn backups(&mut self, ui: &mut egui::Ui) -> Option<Action> {
            ui.heading(tr("Catalog backup and earlier states"));
            ui.label(tr("Backups are catalog-only: originals, sidecars, preferences, run data and previews are not included."));
            let mut action = None;
            if entry(ui, "archive:backupFolder", "Backup directory", &mut self.directory) {
                self.schedule_confirm = false;
                self.point.clear();
                self.backups = None;
                self.point_result = None;
                self.restore_receipt = None;
                self.restore_confirm = false;
            }
            let path_ok = !self.directory.trim().is_empty() && PathBuf::from(self.directory.trim()).is_absolute();
            if button(ui, "archive:backupNow", "Back up catalog to this folder", path_ok && !self.backup_running) {
                action = Some(Action::Command("library.backupNow", json!({"directory":self.directory.trim(),"background":true}), Slot::Backup));
            }
            if button(ui, "archive:backupState", "Poll backup progress", true) {
                action = Some(Action::Command("library.backupState", json!({"waitMs":0}), Slot::Backup));
            }
            if self.backup_running {
                ui.spinner();
                ui.label(tr("Copying and verifying immutable catalog files."));
            }
            if let Some(backup) = self.backup.as_ref().filter(|v| v["backup"].is_object()) {
                let b = &backup["backup"];
                ui.label(format!("{}: {} · {}: {}", tr("Verified backup point"), text(b, "point"), tr("Photos"), number(b, "photos")));
                if b["sourcePinReleaseUncertain"] == true {
                    ui.label(tr("Backup published; source pin release uncertain. Inspect retained pins."));
                }
            }
            if button(ui, "archive:backupPins", "Inspect retained source pins", true) {
                action = Some(Action::Command("library.backupPins", json!({}), Slot::Pins));
            }
            if let Some(pins) = &self.pins {
                ui.small(tr(
                    "A retained source pin may prevent later catalog segment reclamation. Releasing it does not remove a backup point immediately.",
                ));
                for pin in pins["pins"].as_array().into_iter().flatten() {
                    let name = pin["name"].as_str().unwrap_or_default();
                    let r = ui.selectable_label(
                        self.pin == name,
                        format!("{name} · {}", if pin["available"] == true { tr("Point available") } else { tr("Point unavailable or damaged") }),
                    );
                    register(ui, &format!("archive:pin:{name}"), &r);
                    if r.clicked() && !measuring(ui) {
                        self.pin = name.into();
                        self.pin_confirm = false;
                    }
                }
                if !self.pin.is_empty() {
                    check(ui, "archive:pinConfirm", "No backup reader remains; release only this retained pin", &mut self.pin_confirm);
                    if button(ui, "archive:releasePin", "Release selected abandoned pin", self.pin_confirm && !self.backup_running) {
                        action = Some(Action::Command("library.releaseBackupPin", json!({"pin":self.pin,"confirm":true}), Slot::Pins));
                    }
                }
            }
            self.backup_schedule(ui, path_ok, &mut action);
            self.backup_earlier(ui, path_ok, &mut action);
            action
        }
        fn backup_schedule(&mut self, ui: &mut egui::Ui, path_ok: bool, action: &mut Option<Action>) {
            ui.separator();
            ui.strong(tr("Opt-in schedule"));
            ui.label(tr(
                "Requires a previous verified catalog backup and a durable source and destination identity. Runs only in the interactive native app.",
            ));
            if button(ui, "archive:scheduleState", "Read schedule", true) {
                *action = Some(Action::Command("library.backupSchedule", json!({"action":"state"}), Slot::Schedule));
            }
            ui.horizontal(|ui| {
                ui.label(tr("Interval in hours"));
                let r = ui.add(egui::DragValue::new(&mut self.interval_hours).range(1..=744));
                register(ui, "archive:scheduleHours", &r);
                if r.changed() && !measuring(ui) {
                    self.schedule_confirm = false;
                }
            });
            check(ui, "archive:scheduleConfirm", "I want automatic catalog-only backups to this exact folder", &mut self.schedule_confirm);
            if button(ui, "archive:setSchedule", "Enable schedule", path_ok && self.schedule_confirm && !self.backup_running) {
                *action = Some(Action::Command(
                    "library.backupSchedule",
                    json!({"action":"set","directory":self.directory.trim(),"intervalHours":self.interval_hours,"confirm":true}),
                    Slot::Schedule,
                ));
            }
            if button(ui, "archive:disableSchedule", "Disable schedule", true) {
                *action = Some(Action::Command("library.backupSchedule", json!({"action":"disable"}), Slot::Schedule));
            }
            if let Some(state) = &self.schedule {
                let v = &state["schedule"];
                if v.is_object() {
                    ui.label(if v["enabled"] == true { tr("Schedule enabled") } else { tr("Schedule disabled") });
                    ui.small(format!("{}: {}", tr("Next due"), instant(v, "nextDue")));
                    ui.small(format!("{}: {}", tr("Last successful backup"), instant(v, "lastSuccess")));
                    if let Some(e) = v["lastError"].as_str() {
                        ui.label(e);
                    }
                } else {
                    ui.label(tr("No schedule configured"));
                }
                if let Some(e) = state["error"].as_str() {
                    ui.label(e);
                }
            }
        }
        fn backup_earlier(&mut self, ui: &mut egui::Ui, path_ok: bool, action: &mut Option<Action>) {
            ui.separator();
            ui.strong(tr("Earlier catalog states"));
            if button(ui, "archive:listEarlier", "List current-library earlier points", true) {
                *action = Some(Action::Command("library.backupPoints", json!({}), Slot::Earlier));
            }
            if button(ui, "archive:listBackups", "List points in backup folder", path_ok) {
                *action = Some(Action::Command("library.backups", json!({"directory":self.directory.trim()}), Slot::Backups));
            }
            for (external, report) in [(false, self.earlier.as_ref()), (true, self.backups.as_ref())] {
                if let Some(report) = report {
                    ui.strong(if external { tr("Backup folder points") } else { tr("Current library points") });
                    let rows = report.as_array().map(Vec::as_slice).unwrap_or_default();
                    for row in &rows[page(
                        ui,
                        if external { "archive:backupPointsPage" } else { "archive:earlierPointsPage" },
                        rows.len(),
                        &mut self.pages[if external { 4 } else { 3 }],
                    )] {
                        let name = row["name"].as_str().unwrap_or_default();
                        let response = ui.selectable_label(
                            self.point == name && self.point_external == external,
                            format!("{name} · {} {} · {} {}", number(row, "photos"), tr("photos"), number(row, "missing"), tr("missing parts")),
                        );
                        register(ui, &format!("archive:point:{}:{name}", if external { "backup" } else { "local" }), &response);
                        if response.clicked() && !measuring(ui) {
                            self.point = name.into();
                            self.point_external = external;
                            self.point_result = None;
                            self.restore_receipt = None;
                            self.restore_confirm = false;
                        }
                    }
                }
            }
            if !self.point.is_empty() {
                ui.label(format!("{}: {}", tr("Selected point"), self.point));
                if button(
                    ui,
                    "archive:previewPoint",
                    if self.point_external { "Verify backup point" } else { "Preview earlier point" },
                    !self.point_external || path_ok,
                ) {
                    *action = Some(Action::Command(
                        if self.point_external { "library.verifyBackup" } else { "library.previewPoint" },
                        json!({"directory":self.directory.trim(),"point":self.point}),
                        Slot::Point,
                    ));
                }
                if let Some(r) = &self.point_result {
                    ui.label(format!("{}: {}", tr("Photos in result"), number(r, "photos")));
                    if r["verified"] == true {
                        ui.label(tr("Backup point verified."));
                        if let Some(count) = r["pendingXmpInPoint"].as_u64() {
                            ui.label(format!("{}: {count}", tr("Pending automatic XMP requests in this point")));
                        }
                        ui.label(tr("Historical automatic XMP requests from this point will not be replayed."));
                        ui.label(tr("The source review cursor is not restored. Destination preferences remain in effect."));
                    }
                }
                check(
                    ui,
                    "archive:restoreConfirm",
                    "Replace current catalog with selected point; retain current catalog first",
                    &mut self.restore_confirm,
                );
                if button(
                    ui,
                    "archive:restorePoint",
                    "Restore selected catalog point",
                    self.restore_confirm && self.point_result.is_some() && (!self.point_external || path_ok),
                ) {
                    *action = Some(Action::Command(
                        if self.point_external { "library.restoreBackup" } else { "library.restorePoint" },
                        json!({"directory":self.directory.trim(),"point":self.point,"confirm":true}),
                        Slot::Point,
                    ));
                }
            }
        }
        fn cleanup(&mut self, ui: &mut egui::Ui, selected: &[u64]) -> Option<Action> {
            ui.heading(tr("Rejected-photo cleanup"));
            ui.label(tr("Preview before preparing a managed-original quarantine. No permanent delete or space reclaimed. Rejected catalog records retain their original paths; put files back using the receipt."));
            if !cfg!(target_os = "linux") {
                ui.label(tr("Only catalog preview is available on this platform. Managed quarantine needs native filesystem qualification."));
            } else {
                ui.label(tr("Managed quarantine pilot: up to 128 selected paths and 4096 other resolvable catalog paths. Preparation and execution inspect file metadata to refuse aliases. Large or unavailable catalogs are refused."));
                ui.label(tr("Only a qualified managed Copy at its original published path and file identity can be prepared. Legacy, Add and other unqualified imports are refused."));
            }
            let mut action = None;
            if button(ui, "archive:previewRejected", "Preview all rejected library photos", self.job.is_none()) {
                self.prepared_cleanup = None;
                self.cleanup_confirm = false;
                action = Some(Action::Inventory(ArchiveInventoryRequest::CleanupPreview { ids: None }, JobKind::Cleanup));
            }
            if button(ui, "archive:previewSelected", "Preview selected rejected photos", !selected.is_empty() && self.job.is_none()) {
                self.prepared_cleanup = None;
                self.cleanup_confirm = false;
                action = Some(Action::Inventory(
                    ArchiveInventoryRequest::CleanupPreview { ids: Some(selected.iter().copied().map(lightcraft_catalog::PhotoId).collect()) },
                    JobKind::Cleanup,
                ));
            }
            if let Some(report) = &self.cleanup {
                let draft = &report["draft"];
                ui.label(format!("{}: {}", tr("Plan ID"), text(report, "plan")));
                ui.label(format!(
                    "{}: {} · {}: {}",
                    tr("Recorded path bytes"),
                    bytes(draft, "recordedPathBytes"),
                    tr("Reclaimable bytes"),
                    bytes(report, "reclaimableBytes")
                ));
                ui.strong(tr("Catalog preview only"));
                let files = draft["files"].as_array().map(Vec::as_slice).unwrap_or_default();
                ui.label(format!("{}: {}", tr("Distinct recorded paths in plan"), files.len()));
                ui.small(format!("{}: archive-cleanup/{}.json", tr("Full immutable plan in library"), text(report, "plan")));
                for file in &files[page(ui, "archive:cleanupPage", files.len(), &mut self.pages[5])] {
                    ui.separator();
                    ui.strong(text(file, "path"));
                    ui.label(format!("{}: {}", tr("Recorded bytes"), bytes(file, "recordedBytes")));
                    for w in file["warnings"].as_array().into_iter().flatten() {
                        ui.small(warning_label(w.as_str().unwrap_or_default()));
                    }
                    for r in file["references"].as_array().into_iter().flatten() {
                        ui.label(format!("#{} · {} · {} {}", number(r, "id"), text(r, "flag"), number(r, "rating"), tr("stars")));
                    }
                }
                if cfg!(target_os = "linux") && button(ui, "archive:prepareCleanup", "Inspect managed paths and catalog aliases", self.job.is_none())
                {
                    self.prepared_cleanup = None;
                    self.cleanup_confirm = false;
                    action = Some(Action::Command("archive.prepareCleanup", json!({"plan":report["plan"],"confirm":true}), Slot::CleanupPrepare));
                }
            }
            if cfg!(target_os = "linux") {
                if let Some(prepared) = &self.prepared_cleanup {
                    ui.separator();
                    ui.strong(tr("Prepared quarantine"));
                    ui.label(format!("{}: {}", tr("Destination"), text(prepared, "destination")));
                    ui.label(format!("{}: {}", tr("Plan ID"), text(prepared, "plan")));
                    check(
                        ui,
                        "archive:cleanupConfirm",
                        "Move exactly the prepared rejected originals to quarantine. I understand original paths will be unavailable until restored.",
                        &mut self.cleanup_confirm,
                    );
                    if button(ui, "archive:executeCleanup", "Quarantine prepared originals", self.cleanup_confirm && self.job.is_none()) {
                        action = Some(Action::Command(
                            "archive.cleanup",
                            json!({"plan":prepared["plan"],"to":"quarantine","confirm":true}),
                            Slot::CleanupReceipt,
                        ));
                    }
                }
                ui.separator();
                if button(ui, "archive:receipts", "Refresh quarantine receipts", self.job.is_none()) {
                    action = Some(Action::Command("archive.receipts", json!({}), Slot::CleanupReceipt));
                }
                if let Some(report) = &self.receipts {
                    let receipts = report["receipts"].as_array().map(Vec::as_slice).unwrap_or_default();
                    if receipts.len() > 20 {
                        ui.label(format!("{}: {} / {}", tr("Receipts displayed"), 20, receipts.len()));
                    }
                    for receipt in receipts.iter().take(20) {
                        ui.label(format!("{}: {}", tr("Receipt"), text(receipt, "receipt")));
                        if let Some(error) = receipt["error"].as_str() {
                            ui.label(error);
                        }
                        for file in receipt["files"].as_array().into_iter().flatten().take(128) {
                            ui.label(format!("{}: {}", text(file, "status"), text(file, "source")));
                            ui.small(format!("{}: {}", tr("Quarantine recovery path"), text(file, "quarantine")));
                        }
                    }
                }
                let previous = self.receipt_id.clone();
                entry(ui, "archive:receiptId", "Receipt ID to put back", &mut self.receipt_id);
                if previous != self.receipt_id {
                    self.put_back_confirm = false;
                }
                check(ui, "archive:putBackConfirm", "Put back this receipt without overwriting any existing file.", &mut self.put_back_confirm);
                if button(
                    ui,
                    "archive:putBack",
                    "Put back quarantined originals",
                    self.put_back_confirm && !self.receipt_id.trim().is_empty() && self.job.is_none(),
                ) {
                    action = Some(Action::Command("archive.putBack", json!({"receipt":self.receipt_id.trim(),"confirm":true}), Slot::CleanupReceipt));
                }
            }
            action
        }
    }

    /// Reserve the Archive body once so only its detail column can scroll.
    fn split_body(ui: &mut egui::Ui, body_max: f32) -> Option<(egui::Rect, egui::Rect)> {
        let available = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        if !available.is_positive() || !available.is_finite() || body_max <= 0.0 {
            return None;
        }
        let body = egui::Rect::from_min_size(available.min, egui::vec2(available.width(), available.height().min(body_max)));
        ui.allocate_rect(body, egui::Sense::hover());
        if !measuring(ui) {
            crate::widgets::register_geometry(ui.ctx(), "archive:workspaceBody", body);
        }
        let sidebar_width = (body.width() * 0.27).min(222.0);
        let gap = 12.0_f32.min(body.width() * 0.03);
        let split = body.left() + sidebar_width;
        let sidebar = egui::Rect::from_min_max(body.min, egui::pos2(split, body.bottom()));
        let detail = egui::Rect::from_min_max(egui::pos2(split + gap, body.top()), body.max);
        let ink = crate::theme::Tokens::get(ui.ctx()).divider;
        ui.painter().vline(split + gap / 2.0, body.y_range(), egui::Stroke::new(1.0, ink));
        Some((sidebar, detail))
    }

    fn workspace_column(ui: &mut egui::Ui, id: &str, rect: egui::Rect) -> egui::Ui {
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        child
    }

    fn section_rows(state: &mut State, ui: &mut egui::Ui, wide: bool) {
        ui.spacing_mut().item_spacing.y = 9.0;
        if wide {
            let t = crate::theme::Tokens::get(ui.ctx());
            let p = crate::theme::ShellPalette::current(ui.ctx());
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.label(egui::RichText::new(tr("Archive").to_uppercase()).font(t.semibold(12.0)).color(p.muted));
            });
            ui.add_space(4.0);
        }
        for (tab, id, label) in TABS {
            if section_button(ui, id, label, state.tab == tab) {
                state.tab = tab;
            }
        }
    }

    fn sections(state: &mut State, ui: &mut egui::Ui, rect: egui::Rect) {
        let wide = rect.width() >= 200.0 && rect.height() >= 500.0;
        if wide {
            ui.painter().rect_filled(rect, 0.0, archive_card_surface(ui.ctx()));
        }
        let mut nav = workspace_column(ui, "archive-sections", rect);
        crate::widgets::announce_region_at(&nav, egui::accesskit::Role::Toolbar, tr("Archive sections"), rect);
        // Only the navigation column scrolls here. The detail column and
        // modal-authority Return footer remain independently positioned.
        egui::ScrollArea::vertical().id_salt("archive-sections-scroll").max_height(rect.height()).auto_shrink([false, false]).show(&mut nav, |ui| {
            if wide {
                egui::Frame::NONE.inner_margin(egui::Margin::symmetric(5, 0)).show(ui, |ui| section_rows(state, ui, true));
            } else {
                section_rows(state, ui, false);
            }
        });
    }

    // Receipts and live status stay outside the detail scroll; changing a section
    // cannot hide a restore acknowledgement behind a previous scroll offset.
    fn detail_notice(state: &State, ui: &mut egui::Ui, height: f32) {
        if state.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Archive inventory reader running"));
            });
        }
        if let Some(error) = &state.error {
            // A long platform error must not consume the whole workspace. Its
            // complete wording remains readable in this independently bounded notice.
            egui::ScrollArea::vertical().id_salt("archive-error").max_height((height * 0.25).clamp(24.0, 120.0)).show(ui, |ui| {
                ui.add(egui::Label::new(error).wrap());
            });
        }
        if state.tab == Tab::Backups
            && let Some(receipt) = &state.restore_receipt
        {
            crate::widgets::announce_live(&ui.label(format!("{}: {}", tr("Restored catalog records"), number(receipt, "photos"))));
            if let Some(point) = receipt["retainedPoint"].as_str().filter(|name| !name.is_empty()) {
                crate::widgets::announce_live(&ui.label(format!("{}: {point}", tr("Previous catalog retained as"))));
            }
            if let Some(count) = receipt["retiredPendingXmpFromPoint"].as_u64() {
                crate::widgets::announce_live(&ui.label(format!("{}: {count}", tr("Retired pending automatic XMP requests from this point"))));
            }
            ui.label(tr("Historical requests from the restored point are not replayed. Review metadata before explicitly writing sidecars."));
            ui.label(tr("The source review cursor is not restored. Destination preferences remain in effect."));
        }
    }

    fn overview_number(value: Option<u64>) -> String {
        value.map_or_else(|| "—".to_owned(), |n| n.to_string())
    }

    fn overview_card<T>(ui: &mut egui::Ui, show: impl FnOnce(&mut egui::Ui) -> T) -> egui::InnerResponse<T> {
        overview_card_with_vertical_margin(ui, 16, show)
    }

    fn overview_card_with_vertical_margin<T>(
        ui: &mut egui::Ui,
        vertical_margin: i8,
        show: impl FnOnce(&mut egui::Ui) -> T,
    ) -> egui::InnerResponse<T> {
        let palette = crate::theme::ShellPalette::current(ui.ctx());
        egui::Frame::NONE
            .fill(archive_card_surface(ui.ctx()))
            .stroke(egui::Stroke::new(1.0, palette.divider))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::symmetric(16, vertical_margin))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                show(ui)
            })
    }

    fn overview_card_label(ui: &mut egui::Ui, text: impl Into<String>) {
        let t = crate::theme::Tokens::get(ui.ctx());
        let p = crate::theme::ShellPalette::current(ui.ctx());
        ui.label(egui::RichText::new(text).font(t.semibold(16.0)).color(p.text));
    }

    fn overview_metric(ui: &mut egui::Ui, value: Option<u64>, label: &str, caution: bool) {
        let t = crate::theme::Tokens::get(ui.ctx());
        let palette = crate::theme::ShellPalette::current(ui.ctx());
        let ink = match value {
            None => palette.muted,
            Some(n) if caution && n > 0 => t.caution,
            _ => palette.text,
        };
        ui.label(egui::RichText::new(overview_number(value)).font(t.semibold(30.0)).color(ink));
        ui.label(tr(label));
    }

    fn overview_root_card(ui: &mut egui::Ui, facts: OverviewFacts) {
        let wide = ui.available_width() >= 574.0;
        let card = overview_card(ui, |ui| {
            if wide {
                ui.set_min_height(78.0);
                ui.spacing_mut().item_spacing.y = 6.0;
            }
            let entries = [
                (facts.roots.map(|r| r.matching), "Matching roots", false),
                (facts.roots.map(|r| r.displaced), "Different or remounted", true),
                (facts.roots.map(|r| r.unresolved), "Unresolved roots", true),
            ];
            if wide {
                ui.columns(3, |columns| {
                    for (column, (value, label, caution)) in columns.iter_mut().zip(entries) {
                        overview_metric(column, value, label, caution);
                    }
                });
            } else {
                for (value, label, caution) in entries {
                    overview_metric(ui, value, label, caution);
                }
            }
            ui.small(if facts.roots.is_some() { tr("Root identity, not file accessibility.") } else { tr("Not assessed") });
        });
        if !measuring(ui) {
            if wide {
                let rect = card.response.rect;
                let inner = rect.shrink(16.0);
                let line = egui::Stroke::new(1.0, crate::theme::ShellPalette::current(ui.ctx()).divider);
                for fraction in [1.0 / 3.0, 2.0 / 3.0] {
                    let x = inner.left() + inner.width() * fraction;
                    ui.painter().vline(x, inner.top()..=(inner.top() + 56.0).min(inner.bottom()), line);
                }
            }
            crate::widgets::register_geometry(ui.ctx(), "archive:overviewRootCard", card.response.rect);
        }
    }

    fn overview_count_actions(state: &mut State, ui: &mut egui::Ui, facts: OverviewFacts) -> Option<Action> {
        let mut action = None;
        let counts = if facts.records.is_some() { "Refresh recorded counts" } else { "Load catalog counts" };
        if overview_action(ui, "archive:overviewLoadCounts", counts, state.job.is_none(), 0.0, 34.0, facts.records.is_none()) {
            action = Some(Action::Inventory(ArchiveInventoryRequest::Storage { by: state.group, inspect_paths: None }, JobKind::Storage));
        }
        if overview_action(ui, "archive:overviewCheckLocations", "Check location identities", state.job.is_none(), 0.0, 34.0, false) {
            action = Some(Action::Inventory(ArchiveInventoryRequest::Volumes { inspect: true, candidates: vec![] }, JobKind::Drives));
        }
        action
    }

    fn overview_section_title(ui: &mut egui::Ui, text: &str) {
        let t = crate::theme::Tokens::get(ui.ctx());
        let p = crate::theme::ShellPalette::current(ui.ctx());
        ui.label(egui::RichText::new(tr(text)).font(t.semibold(20.0)).color(p.text));
    }

    fn overview_attention_header(state: &mut State, ui: &mut egui::Ui, facts: OverviewFacts) -> Option<Action> {
        let t = crate::theme::Tokens::get(ui.ctx());
        let p = crate::theme::ShellPalette::current(ui.ctx());
        let measure = |label: &str| ui.painter().layout_no_wrap(tr(label).to_owned(), t.font(14.0), p.text).size().x + 28.0;
        let title_width = ui.painter().layout_no_wrap(tr("Needs attention").to_owned(), t.semibold(20.0), p.text).size().x;
        let counts_width = measure(if facts.records.is_some() { "Refresh recorded counts" } else { "Load catalog counts" });
        let actions_width = counts_width + measure("Check location identities");
        let spacing = ui.spacing().item_spacing.x * 4.0;
        if ui.available_width() >= (title_width + actions_width + spacing + 24.0).max(720.0) {
            ui.horizontal(|ui| {
                overview_section_title(ui, "Needs attention");
                // Leave the actual action pair in the same row, aligned with
                // real card right edges rather than underneath the dashboard.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| overview_count_actions(state, ui, facts)).inner
            })
            .inner
        } else {
            let action = ui.horizontal_wrapped(|ui| overview_count_actions(state, ui, facts)).inner;
            overview_section_title(ui, "Needs attention");
            action
        }
    }

    /// A real status card and its existing navigation-only action. The text
    /// remains full and can wrap, while the 44pt action column hugs the right
    /// edge on a wide page; narrow pages retain both in ordinary flow.
    fn overview_card_action(ui: &mut egui::Ui, id: &str, label: &str, compact_unassessed: bool, content: impl FnOnce(&mut egui::Ui)) -> bool {
        let t = crate::theme::Tokens::get(ui.ctx());
        let p = crate::theme::ShellPalette::current(ui.ctx());
        let action_width = (ui.painter().layout_no_wrap(tr(label).to_owned(), t.font(14.0), p.text).size().x + 28.0).max(170.0);
        let horizontal_room = (action_width + 270.0).max(520.0);
        // Only a genuinely short, unassessed status on a short viewport
        // can give back its spare vertical room. A measured action column
        // must still fit inside the actual card margins and border. Do not
        // compress assessed/partial/stale evidence or the desktop reference.
        let reference = archive_reference_spacing(ui);
        let compact = compact_unassessed && !reference && ui.ctx().content_rect().height() <= 760.0 && ui.available_width() - 34.0 >= horizontal_room;
        let row_height = if compact {
            44.0
        } else if reference {
            78.0
        } else {
            68.0
        };
        overview_card_with_vertical_margin(ui, if compact { 10 } else { 16 }, |ui| {
            if row_height > 68.0 {
                ui.set_min_height(66.0);
            }
            if ui.available_width() >= horizontal_room {
                ui.horizontal_top(|ui| {
                    let left = (ui.available_width() - action_width - 18.0).max(1.0);
                    ui.allocate_ui_with_layout(egui::vec2(left, row_height), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_max_width(left);
                        ui.set_min_width(left);
                        ui.spacing_mut().item_spacing.y = 5.0;
                        content(ui);
                    });
                    ui.add_space((18.0 - ui.spacing().item_spacing.x * 2.0).max(0.0));
                    ui.allocate_ui_with_layout(egui::vec2(action_width, row_height), egui::Layout::top_down(egui::Align::Center), |ui| {
                        ui.add_space((row_height - 44.0) * 0.5);
                        overview_action(ui, id, label, true, action_width, 44.0, false)
                    })
                    .inner
                })
                .inner
            } else {
                content(ui);
                overview_action(ui, id, label, true, 0.0, 34.0, false)
            }
        })
        .inner
    }

    fn overview_attention(state: &mut State, ui: &mut egui::Ui, facts: OverviewFacts) {
        let compact_unassessed = facts.roots.is_none() && facts.paths.is_none() && !facts.stale;
        if overview_card_action(ui, "archive:overviewLocations", "Show locations…", compact_unassessed, |ui| {
            match facts.roots {
                None => {
                    overview_card_label(ui, tr("Location identity not assessed"));
                }
                Some(_) if facts.locations == Some(0) => {
                    ui.label(tr("No recorded locations"));
                }
                Some(roots) if roots.displaced == 0 && roots.unresolved == 0 => {
                    ui.label(tr("No root identity issues reported"));
                }
                Some(roots) => {
                    overview_card_label(ui, format!("{} {}", roots.displaced + roots.unresolved, tr("root groups need review")));
                    // Root issue counts are displayed from the exact snapshot.
                    // Resolve the rows in Locations where every full path and
                    // mark is available; no speculative repair per path.
                    if let Some(rows) = state.drives.as_ref().and_then(|r| root_rows(&r.value)) {
                        for row in rows.filter(|row| row["status"] != "online").take(3) {
                            ui.label(text(row, "root"));
                            ui.small(drive_status(row["status"].as_str().unwrap_or_default()));
                        }
                        if roots.displaced + roots.unresolved > 3 {
                            ui.small(tr("More in Locations"));
                        }
                    }
                }
            }
            if let Some(paths) = facts.paths
                && paths.missing + paths.unresolved + paths.unreadable > 0
            {
                ui.small(format!(
                    "{} {} · {} {}",
                    paths.missing,
                    tr("missing at path"),
                    paths.unresolved + paths.unreadable,
                    tr("unresolved or unreadable in inspected subset")
                ));
            }
        }) {
            state.tab = Tab::Drives;
        }
    }

    fn overview_coverage(ui: &mut egui::Ui, paths: PathFacts) {
        let palette = crate::theme::ShellPalette::current(ui.ctx());
        let caption = format!("{} / {} {}", paths.visited, paths.total, tr("paths inspected"));
        ui.label(&caption);
        let (track, response) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(1.0), 8.0), egui::Sense::hover());
        ui.painter().rect(track, 3.0, palette.control, egui::Stroke::new(1.0, palette.divider), egui::StrokeKind::Inside);
        if paths.total > 0 {
            let fraction = paths.visited as f64 / paths.total as f64;
            let filled = egui::Rect::from_min_size(track.min, egui::vec2(track.width() * fraction as f32, track.height()));
            if filled.is_positive() {
                ui.painter().rect_filled(filled, 3.0, palette.muted);
            }
        }
        let description = format!("{caption}. {}", tr("Metadata inspection coverage, not an archive health score."));
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &description));
        crate::widgets::screen_reader_name(ui.ctx(), response.id, &description);
        if !measuring(ui) {
            crate::widgets::register_geometry(ui.ctx(), "archive:overviewCoverage", track);
        }
        if paths.visited < paths.total {
            ui.small(tr("Partial inventory"));
        } else if paths.total == 0 {
            ui.small(tr("No recorded paths to inspect"));
        }
        ui.horizontal_wrapped(|ui| {
            for (name, n) in [
                ("Found at path", paths.found),
                ("Missing at path", paths.missing),
                ("Unverified root", paths.unresolved),
                ("Unreadable", paths.unreadable),
            ] {
                ui.label(format!("{} {n}", tr(name)));
            }
        });
    }

    fn overview_files(state: &mut State, ui: &mut egui::Ui, facts: OverviewFacts) {
        let compact_unassessed = facts.roots.is_none() && facts.paths.is_none() && !facts.stale;
        if overview_card_action(ui, "archive:overviewPaths", "Inspect paths…", compact_unassessed, |ui| {
            overview_card_label(ui, tr("File path inspection"));
            if let Some(paths) = facts.paths {
                overview_coverage(ui, paths);
            } else {
                ui.label(tr("Not assessed"));
            }
        }) {
            // Navigate to the existing bounded metadata control. No
            // inspection, verification or original read on this click.
            state.tab = Tab::Storage;
        }
    }

    fn overview_catalog_point(state: &State, ui: &mut egui::Ui, generation: u64) {
        overview_card_label(ui, tr("Catalog restore point"));
        match overview_backup(state, generation) {
            CatalogPoint::Unassessed => {
                ui.heading(tr("Not assessed"));
            }
            CatalogPoint::Earlier(at) => {
                if let Some(date) = chrono::DateTime::from_timestamp(at, 0) {
                    ui.heading(date.format("%Y-%m-%d %H:%M UTC").to_string());
                }
                ui.small(tr("Earlier point in current library"));
            }
            CatalogPoint::Backup(point, count) => {
                ui.heading(tr("Loaded verified catalog backup"));
                ui.label(point);
                ui.small(format!("{count} {}", tr("catalog records")));
                if state.backup.as_ref().is_some_and(|v| v["backup"]["sourcePinReleaseUncertain"] == true) {
                    ui.small(tr("Source pin release uncertain; see Backups"));
                }
            }
        }
        ui.small(tr("Does not include originals or sidecars."));
    }

    fn overview_originals(ui: &mut egui::Ui) {
        overview_card_label(ui, tr("Originals backup"));
        ui.heading(tr("Not assessed"));
        ui.small(tr("A catalog restore point is not an originals backup."));
    }

    fn overview_backups(state: &State, ui: &mut egui::Ui, generation: u64) {
        overview_section_title(ui, "Backups");
        if ui.available_width() >= 540.0 {
            let old_gap = ui.spacing().item_spacing.x;
            if archive_reference_spacing(ui) {
                ui.spacing_mut().item_spacing.x = 15.0;
            }
            ui.columns(2, |columns| {
                overview_card(&mut columns[0], |ui| {
                    ui.set_min_height(104.0);
                    overview_catalog_point(state, ui, generation);
                });
                overview_card(&mut columns[1], |ui| {
                    ui.set_min_height(104.0);
                    overview_originals(ui);
                });
            });
            ui.spacing_mut().item_spacing.x = old_gap;
        } else {
            overview_card(ui, |ui| overview_catalog_point(state, ui, generation));
            overview_card(ui, overview_originals);
        }
    }

    fn overview_receipt(state: &mut State, ui: &mut egui::Ui, generation: u64) {
        if state.generation != Some(generation) {
            return;
        }
        if let Some(receipt) = &state.restore_receipt {
            ui.separator();
            ui.label(format!("{}: {}", tr("Loaded restore receipt · catalog records"), number(receipt, "photos")));
            if button(ui, "archive:overviewReceipt", "View receipt…", true) {
                state.tab = Tab::Backups;
            }
        } else if state.receipts.as_ref().and_then(|r| r["receipts"].as_array()).is_some_and(|rows| !rows.is_empty()) {
            ui.separator();
            ui.label(tr("Loaded quarantine receipts"));
            if button(ui, "archive:overviewReceipt", "View receipts…", true) {
                state.tab = Tab::Cleanup;
            }
        }
    }

    /// A title action selects the existing Backups review, never executes a
    /// backup. The SDK owns the modal layer and reserved title focus stop.
    fn title_backup(state: &mut State, app: &LightcraftApp, ui: &mut egui::Ui, slot: craft::ui::dialog::TitleSlot) -> bool {
        let caption = tr("Back up catalog…");
        let t = crate::theme::Tokens::get(ui.ctx());
        let p = crate::theme::ShellPalette::current(ui.ctx());
        let width = (ui.painter().layout_no_wrap(caption.to_owned(), t.font(14.0), p.text).size().x + 28.0).max(169.0);
        let room = slot.rect();
        // The SDK decides the actual title height. Do not draw past it or
        // truncate a translated action: the ordinary body button remains.
        if room.width() < width + 12.0 || room.height() < 28.0 {
            return false;
        }
        slot.hold(ui, |ui, room| {
            let height = room.height().min(34.0);
            let rtl = craft::ui::runtime::env::Env::of(ui).direction.is_rtl();
            let x = if rtl { room.left() + 12.0 } else { room.right() - 12.0 - width };
            let rect = egui::Rect::from_min_size(egui::pos2(x, room.center().y - height / 2.0), egui::vec2(width, height));
            let geometry = [rect.left().to_bits(), rect.top().to_bits(), rect.width().to_bits(), rect.height().to_bits()];
            let live = ui.is_enabled() && !measuring(ui) && matches!(app.ui.dialog, Some(crate::state::Dialog::Archive));
            let owner = egui::Id::unique(("archive-title-backups", app.session.library_generation(), app.ui.workstation_revision, geometry));
            let shown = Button::new(caption.to_owned())
                .id(owner)
                .enabled(live)
                .tooltip(caption.to_owned())
                .painted("")
                .variant(overview_action_variant(ui.ctx(), false))
                .show_at(ui, rect);
            register(ui, "archive:overviewBackups", &shown.response);
            if !measuring(ui) {
                let ink = if live { p.text } else { p.muted };
                ui.painter().text(shown.response.rect.center(), egui::Align2::CENTER_CENTER, caption, t.font(14.0), ink);
            }
            if live && !ui.ctx().will_discard() && shown.clicked() {
                state.tab = Tab::Backups;
            }
        });
        true
    }

    fn overview_header(state: &mut State, ui: &mut egui::Ui, facts: OverviewFacts, header_backup: bool) {
        let title = |ui: &mut egui::Ui| {
            let t = crate::theme::Tokens::get(ui.ctx());
            let p = crate::theme::ShellPalette::current(ui.ctx());
            ui.label(egui::RichText::new(tr("Your archive")).font(t.semibold(34.0)).color(p.text));
        };
        let backup = if ui.available_width() >= 540.0 {
            ui.horizontal(|ui| {
                title(ui);
                !header_backup
                    && ui
                        .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            overview_action(ui, "archive:overviewBackups", "Back up catalog…", true, 168.0, 36.0, false)
                        })
                        .inner
            })
            .inner
        } else {
            title(ui);
            !header_backup && button(ui, "archive:overviewBackups", "Back up catalog…", true)
        };
        if backup {
            state.tab = Tab::Backups;
        }
        ui.label(format!(
            "{} {} · {} {} · {} {}",
            overview_number(facts.records),
            tr("catalog records"),
            overview_number(facts.recorded_paths),
            tr("recorded paths"),
            overview_number(facts.locations),
            tr("location groups")
        ));
        if facts.stale {
            ui.small(tr("Catalog changed; refresh inventory."));
        }
    }

    fn overview(state: &mut State, ui: &mut egui::Ui, generation: u64, revision: u64, header_backup: bool) -> Option<Action> {
        let facts = overview_facts(state, generation, revision);
        let wide = ui.available_width() >= 640.0;
        let inset = if wide { 26 } else { 8 };
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(inset, if wide { 20 } else { 14 }))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;
                let reference = archive_reference_spacing(ui);
                overview_header(state, ui, facts, header_backup);
                if reference {
                    ui.add_space(11.0);
                }
                overview_root_card(ui, facts);
                if reference {
                    ui.add_space(4.0);
                }
                let action = overview_attention_header(state, ui, facts);
                overview_attention(state, ui, facts);
                overview_files(state, ui, facts);
                if reference {
                    ui.add_space(12.0);
                }
                overview_backups(state, ui, generation);
                overview_receipt(state, ui, generation);
                action
            })
            .inner
    }

    fn detail(state: &mut State, app: &LightcraftApp, ui: &mut egui::Ui, rect: egui::Rect, header_backup: bool) -> Option<Action> {
        if state.tab == Tab::Overview {
            ui.painter().rect_filled(rect, 0.0, archive_canvas_surface(ui.ctx()));
        }
        let mut detail = workspace_column(ui, "archive-detail", rect);
        let ui = &mut detail;
        if !app.session.library.as_ref().is_some_and(|l| l.on_disk) {
            ui.label(tr("Archive tools require an open native library. The demo and browser libraries do not contain archive files."));
            return None;
        }
        detail_notice(state, ui, rect.height());
        let selected: Vec<_> = app.session.selection.ids.iter().map(|id| id.0).collect();
        let room = (rect.bottom() - ui.cursor().top()).max(1.0);
        let scroll =
            egui::ScrollArea::vertical().id_salt(("archive-detail-scroll", state.tab)).max_height(room).auto_shrink([false, false]).show(ui, |ui| {
                match state.tab {
                    Tab::Overview => overview(state, ui, app.session.library_generation(), app.session.catalog.revision, header_backup),
                    Tab::Drives => state.drives(ui, app.session.catalog.revision),
                    Tab::Health => state.health(ui, &selected),
                    Tab::Storage => state.storage(ui, app.session.catalog.revision),
                    Tab::Duplicates => state.duplicates(ui),
                    Tab::Backups => state.backups(ui),
                    Tab::Cleanup => state.cleanup(ui, &selected),
                }
            });
        if !measuring(ui) {
            crate::widgets::register_geometry(ui.ctx(), "archive:scrollRoom", scroll.inner_rect.intersect(rect));
        }
        scroll.inner
    }

    pub(crate) fn body(app: &mut LightcraftApp, ui: &mut egui::Ui, body_max: f32) {
        body_with_title(app, ui, body_max, None);
    }

    pub(crate) fn body_with_title(app: &mut LightcraftApp, ui: &mut egui::Ui, body_max: f32, slot: Option<craft::ui::dialog::TitleSlot>) {
        let Some((sidebar, room)) = split_body(ui, body_max) else { return };
        let mut state = std::mem::take(&mut app.archive_ui);
        if !measuring(ui) {
            state.follow(app.session.library_generation());
            state.poll_inventory(app, ui.ctx());
        }
        let native = app.session.library.as_ref().is_some_and(|l| l.on_disk);
        // This is the same State and Backups page as the compact body
        // control. When a real title slot exists it is the only quick action.
        let header_backup = native && slot.is_some_and(|slot| title_backup(&mut state, app, ui, slot));
        sections(&mut state, ui, sidebar);
        let action = detail(&mut state, app, ui, room, header_backup);
        if !native {
            app.archive_ui = state;
            return;
        }
        if !measuring(ui) {
            if let Some(action) = action {
                match action {
                    Action::Inventory(request, kind) => state.inventory(app, ui.ctx(), request, kind),
                    Action::Command(id, params, slot) => state.command(app, id, params, slot),
                }
            } else if state.health_running {
                state.command(app, "archive.verify", json!({"action":"poll"}), Slot::Health);
                ui.ctx().request_repaint_after(Duration::from_millis(250));
            } else if state.backup_running {
                state.command(app, "library.backupState", json!({"waitMs":0}), Slot::Backup);
                ui.ctx().request_repaint_after(Duration::from_millis(250));
            }
        }
        app.archive_ui = state;
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::{Services, headless::Headless, state::Dialog};
        use lightcraft_catalog::{Flag, Op, Photo, PhotoId, Source};

        #[test]
        fn review_archive_status_requires_explicit_current_inspected_snapshot() {
            let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("review-archive-status", 3, [640, 480]);
            let mut h = Headless::new(lib.app(), [1440.0, 900.0], 1.0);
            let ids = h.app.session.visible_cloned();
            h.app.run("view.cull", json!({"ids":ids})).unwrap();
            h.step();
            h.step();
            let archive_text = |h: &Headless| h.painted_text().into_iter().filter(|s| s.starts_with("Archive")).collect::<Vec<_>>();
            assert_eq!(archive_text(&h), vec!["Archive"]);
            // Synthetic cached engine response, not a claimed actual drive probe.
            // Same root status schema as archive.volumes; the chrome must not
            // start a probe merely by drawing or invent status for unknown.
            let report = |inspected: bool| {
                json!({"inspected":inspected,"volumes":[
                    {"root":"/fixture/a","volumeId":"volume:a","status":"offline"},
                    {"root":"/fixture/b","volumeId":"volume:b","status":"unknown"},
                    {"root":"/fixture/c","volumeId":"volume:c","status":"online"}
                ]})
            };
            h.app.archive_ui.generation = Some(h.app.session.library_generation());
            h.app.archive_ui.drives = Some(Inventory { revision: h.app.session.catalog.revision, value: report(false) });
            h.step();
            h.step();
            assert_eq!(archive_text(&h), vec!["Archive"]);
            h.app.archive_ui.drives.as_mut().unwrap().value = report(true);
            h.step();
            h.step();
            assert_eq!(archive_text(&h), vec!["Archive · 1 offline"]);
            h.app.archive_ui.drives.as_mut().unwrap().revision = h.app.session.catalog.revision.wrapping_sub(1);
            h.step();
            h.step();
            assert_eq!(archive_text(&h), vec!["Archive"]);
            h.app.archive_ui.drives.as_mut().unwrap().revision = h.app.session.catalog.revision;
            h.app.archive_ui.generation = None;
            h.step();
            h.step();
            assert_eq!(archive_text(&h), vec!["Archive"]);
            assert!(h.app.archive_ui.job.is_none(), "Review never probes drives itself");
        }

        const ARCHIVE_WORKSPACE_WAIT: Duration = Duration::from_secs(20);

        fn workspace_click(h: &mut Headless, id: &str) {
            let hit = crate::control::widget_hit(&h.app, id).unwrap_or_else(|| panic!("missing actual {id}"));
            assert!(
                hit.enabled
                    && hit.interact_rect.is_positive()
                    && crate::control::widget_target_visible(&h.view.ctx, Some(hit), hit.interact_rect.center()),
                "unreachable or covered {id}: {hit:?}"
            );
            let r = h.request("ui.clickWidget", json!({"id":id}), ARCHIVE_WORKSPACE_WAIT);
            assert_eq!(r["ok"], true, "{id}: {r}");
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
        }

        fn workspace_key(h: &mut Headless, key: &str, cmd: bool) {
            let r = h.request("ui.key", json!({"key":key,"cmd":cmd}), ARCHIVE_WORKSPACE_WAIT);
            assert_eq!(r["ok"], true, "{key}: {r}");
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
        }

        fn archive_workspace_rect(h: &Headless, id: &str) -> egui::Rect {
            crate::control::widget_rect(&h.app, id).unwrap_or_else(|| panic!("missing actual foreground geometry {id}"))
        }

        fn assert_archive_foreground(h: &Headless, previous: &str) {
            let content = h.view.ctx.content_rect();
            let usable = egui::Rect::from_min_max(egui::pos2(content.left(), content.top() + crate::theme::SHELL_TITLE_HEIGHT), content.max);
            let foreground = archive_workspace_rect(h, "dialog:window");
            let scroll = archive_workspace_rect(h, "archive:scrollRoom");
            let area = |r: egui::Rect| r.width() * r.height();
            assert!(
                foreground.is_positive()
                    && content.expand(1.0).contains_rect(foreground)
                    && area(foreground.intersect(usable)) >= 0.90 * area(usable),
                "Archive still occupies a small centered utility sheet: {foreground:?} vs usable {usable:?}"
            );
            assert!(
                scroll.is_positive() && foreground.expand(1.0).contains_rect(scroll) && scroll.height() >= content.height() - 180.0,
                "Archive detail needs its full-height workspace, not an auto-shrunk dialog body: {scroll:?} in {foreground:?}"
            );
            let back = archive_workspace_rect(h, "button:dialogOk");
            let hit = crate::control::widget_hit(&h.app, "button:dialogOk").expect("real visible return action");
            assert!(
                foreground.contains_rect(back)
                    && hit.enabled
                    && hit.interact_rect.expand(1.0).contains_rect(back)
                    && crate::control::widget_target_visible(&h.view.ctx, Some(hit), back.center()),
                "return action must always be visibly reachable: {back:?}, {hit:?}"
            );
            let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("actual AccessKit tree");
            let node_id = hit.id.accesskit_id();
            let back_node = tree.update().nodes.iter().find(|(id, _)| *id == node_id).expect("real return accessibility node");
            let back_name = back_node.1.label().unwrap_or_default();
            assert!(
                (back_name.contains("Return") || back_name.contains("Back")) && back_name.contains(previous),
                "name the exact prior workstation, not just Close: {back_name:?}"
            );
            assert!(
                h.painted_text().iter().any(|text| text.contains(previous) && (text.contains("Return") || text.contains("Back"))),
                "the return destination is visibly named"
            );
        }

        fn assert_archive_pinned_sections(h: &Headless, current: Tab) {
            use egui::accesskit::Toggled;
            let foreground = archive_workspace_rect(h, "dialog:window");
            let scroll = archive_workspace_rect(h, "archive:scrollRoom");
            let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("actual AccessKit tree");
            let mut previous = None;
            for (tab, id, label) in TABS {
                let r = archive_workspace_rect(h, id);
                let hit = crate::control::widget_hit(&h.app, id).expect("actual section response");
                assert!(
                    r.is_positive()
                        && foreground.contains_rect(r)
                        && r.right() <= scroll.left()
                        && hit.enabled
                        && crate::control::widget_target_visible(&h.view.ctx, Some(hit), r.center()),
                    "section must remain pinned at the left of the scrollable detail: {id} {r:?}, {scroll:?}"
                );
                if let Some(prev) = previous {
                    assert!(r.top() >= prev, "sections should be vertically navigable, not a row of small dialog tabs");
                }
                previous = Some(r.bottom());
                let node_id = hit.id.accesskit_id();
                let node = &tree.update().nodes.iter().find(|(key, _)| *key == node_id).expect("real accessible section").1;
                assert!(node.label().is_some_and(|name| name.contains(label)), "{id}: {node:?}");
                assert!(
                    node.is_selected() == Some(tab == current) || node.toggled() == Some(if tab == current { Toggled::True } else { Toggled::False }),
                    "actual accessibility must distinguish the active Archive section: {id} {node:?}"
                );
            }
        }

        /// Measured desktop anchors from the approved 1440×900 Archive
        /// concept, with the real idle (not fictitious assessed) evidence.
        fn assert_wide_archive_reference(h: &Headless) {
            let body = archive_workspace_rect(h, "archive:workspaceBody");
            let overview = archive_workspace_rect(h, "archive:overview");
            let drives = archive_workspace_rect(h, "archive:drives");
            let root = archive_workspace_rect(h, "archive:overviewRootCard");
            let counts = archive_workspace_rect(h, "archive:overviewLoadCounts");
            let locations = archive_workspace_rect(h, "archive:overviewCheckLocations");
            let backup = archive_workspace_rect(h, "archive:overviewBackups");
            assert!((body.top() - 59.0).abs() <= 4.0, "actual masthead/body boundary {body:?}");
            assert!(
                h.painted_text().iter().any(|s| s.contains("teststrip") && s.contains("Archive")),
                "real SDK title includes app brand and Archive"
            );
            assert!(h.painted_text().iter().any(|s| s == "ARCHIVE"), "visible navigation section title");
            assert!((overview.left() - 13.0).abs() <= 4.0 && (overview.height() - 36.0).abs() <= 1.0);
            assert!((overview.top() - 117.0).abs() <= 12.0 && (drives.top() - overview.top() - 45.0).abs() <= 2.0);
            assert!((root.left() - 269.0).abs() <= 8.0 && (root.top() - 171.0).abs() <= 20.0 && root.width() >= 1100.0);
            let modal = archive_workspace_rect(h, "dialog:window");
            assert!(
                backup.width() >= 166.0 && backup.height() >= 28.0 && modal.contains_rect(backup) && backup.bottom() <= body.top(),
                "the actual Backup action belongs to the real modal title: {backup:?} vs {body:?}"
            );
            assert_eq!(h.app.widgets.iter().filter(|(id, _)| id == "archive:overviewBackups").count(), 1);
            assert!((backup.right() - root.right()).abs() <= 24.0);
            assert!((counts.center().y - locations.center().y).abs() <= 4.0);
            assert!(counts.left().min(locations.left()) > root.center().x && counts.intersect(locations).area() <= 0.0);
            assert!(counts.height() >= 32.0 && locations.height() >= 32.0);
            let show = archive_workspace_rect(h, "archive:overviewLocations");
            let inspect = archive_workspace_rect(h, "archive:overviewPaths");
            for (id, r) in [("archive:overviewLocations", show), ("archive:overviewPaths", inspect)] {
                let hit = crate::control::widget_hit(&h.app, id).expect("actual overview action");
                assert!(r.width() >= 166.0 && r.height() >= 42.0 && (r.right() - (root.right() - 16.0)).abs() <= 8.0, "{id} {r:?}");
                assert!(hit.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(hit), r.center()));
            }
            assert!(show.bottom() < inspect.top());
        }

        #[test]
        fn wide_archive_reference_uses_real_anchored_controls_without_implicit_work() {
            let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("archive-reference-overview", 3, [640, 480]);
            let mut h = Headless::new(lib.on_disk_app(), [1440.0, 900.0], 1.0);
            h.view.ctx.enable_accesskit();
            h.app.run("lens.grid", json!({})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            let before = (h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone());
            let physical = workspace_physical(&h);
            for theme in ["paper", "charcoal"] {
                h.app.run("view.theme", json!({"theme":theme})).unwrap();
                assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
                workspace_click(&mut h, "archive:open");
                assert_archive_foreground(&h, "Library");
                assert_archive_pinned_sections(&h, Tab::Overview);
                assert_wide_archive_reference(&h);
                assert_archive_no_implicit_work(&h);
                workspace_click(&mut h, "archive:overviewLocations");
                assert_eq!(h.app.archive_ui.tab, Tab::Drives);
                assert_archive_no_implicit_work(&h);
                workspace_click(&mut h, "archive:overview");
                workspace_click(&mut h, "archive:overviewPaths");
                assert_eq!(h.app.archive_ui.tab, Tab::Storage);
                assert_archive_no_implicit_work(&h);
                workspace_click(&mut h, "archive:overview");
                workspace_click(&mut h, "archive:overviewBackups");
                assert_eq!(h.app.archive_ui.tab, Tab::Backups);
                assert_archive_no_implicit_work(&h);
                workspace_click(&mut h, "archive:overview");
                workspace_click(&mut h, "button:dialogOk");
                assert!(h.app.ui.dialog.is_none());
                assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
                assert_eq!(workspace_physical(&h), physical);
            }
        }

        fn backup_action_ax(h: &Headless) -> egui::accesskit::NodeId {
            let hit = crate::control::widget_hit(&h.app, "archive:overviewBackups").expect("actual Backup action");
            let id = hit.id.accesskit_id();
            let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("actual AX tree");
            let node = &tree.update().nodes.iter().find(|(key, _)| *key == id).expect("real Backup node").1;
            assert_eq!(node.role(), egui::accesskit::Role::Button);
            assert!(node.supports_action(egui::accesskit::Action::Click));
            assert!(node.label().is_some_and(|v| v.contains("Back up catalog")));
            let r = archive_workspace_rect(h, "archive:overviewBackups");
            assert!(hit.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(hit), r.center()));
            id
        }

        fn click_backup_ax(h: &mut Headless, id: egui::accesskit::NodeId) {
            h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::Click,
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: id,
                data: None,
            }));
            h.step();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
        }

        fn backup_pointer(h: &mut Headless, at: egui::Pos2, pressed: bool) {
            h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
        }

        #[test]
        fn archive_title_backup_is_modal_scoped_and_has_one_real_compact_fallback() {
            let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("archive-title-backup", 3, [640, 480]);
            let mut h = Headless::new(lib.on_disk_app(), [1440.0, 900.0], 1.0);
            h.view.ctx.enable_accesskit();
            h.app.run("lens.grid", json!({})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            let before = (h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone());
            let physical = workspace_physical(&h);
            let undo = h.app.session.undo.len();
            let journal = h.app.session.journal.clone();
            workspace_click(&mut h, "archive:open");
            assert_archive_foreground(&h, "Library");
            assert_wide_archive_reference(&h);
            let old = backup_action_ax(&h);
            let at = archive_workspace_rect(&h, "archive:overviewBackups").center();
            h.events.push(egui::Event::PointerMoved(at));
            h.step();
            backup_pointer(&mut h, at, true);
            // Close and reopen the same modal without another paint. The
            // title action belongs to the old workstation revision.
            h.app.run("view.back", json!({})).unwrap();
            h.app.run("archive.open", json!({})).unwrap();
            backup_pointer(&mut h, at, false);
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            assert_eq!(h.app.archive_ui.tab, Tab::Overview);
            let current = backup_action_ax(&h);
            assert_ne!(old, current);
            click_backup_ax(&mut h, old);
            assert_eq!(h.app.archive_ui.tab, Tab::Overview);
            click_backup_ax(&mut h, current);
            assert_eq!(h.app.archive_ui.tab, Tab::Backups);
            assert_archive_no_implicit_work(&h);
            workspace_click(&mut h, "archive:overview");
            h.size = egui::vec2(1025.0, 700.0);
            h.step();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            let fallback = archive_workspace_rect(&h, "archive:overviewBackups");
            assert!(archive_workspace_rect(&h, "archive:scrollRoom").contains_rect(fallback));
            assert_eq!(h.app.widgets.iter().filter(|(id, _)| id == "archive:overviewBackups").count(), 1);
            backup_action_ax(&h);
            workspace_click(&mut h, "archive:overviewBackups");
            assert_eq!(h.app.archive_ui.tab, Tab::Backups);
            assert_archive_no_implicit_work(&h);
            workspace_click(&mut h, "button:dialogOk");
            assert!(h.app.ui.dialog.is_none());
            assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
            assert_eq!(workspace_physical(&h), physical);
            assert_eq!(h.app.session.journal, journal);
            assert_eq!(h.app.session.undo.len(), undo);
        }

        fn assert_archive_no_implicit_work(h: &Headless) {
            let state = &h.app.archive_ui;
            assert!(state.job.is_none() && state.drives.is_none() && state.storage.is_none() && state.duplicates.is_none() && state.pair.is_none());
            assert!(state.health.is_none() && !state.health_running && state.backup.is_none() && !state.backup_running && state.schedule.is_none());
            assert!(state.earlier.is_none() && state.backups.is_none() && state.point_result.is_none() && state.restore_receipt.is_none());
            assert!(state.pins.is_none() && state.cleanup.is_none() && state.prepared_cleanup.is_none() && state.receipts.is_none());
            assert!(
                !state.health_confirm
                    && !state.pair_confirm
                    && !state.schedule_confirm
                    && !state.restore_confirm
                    && !state.pin_confirm
                    && !state.cleanup_confirm
                    && !state.put_back_confirm,
                "navigation cannot confer original-byte, schedule, restore or quarantine authority"
            );
        }

        fn workspace_physical(h: &Headless) -> Vec<(PhotoId, Flag, u8, Option<lightcraft_catalog::ColorLabel>, bool)> {
            h.app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label, p.deleted)).collect()
        }

        /// A large registered front rectangle is not enough. Drives is
        /// deliberately idle and nearly empty; its lower detail must be an
        /// opaque archive surface, not the colorful authored photo behind it.
        fn assert_archive_opaque_detail(h: &Headless) {
            let scroll = archive_workspace_rect(h, "archive:scrollRoom");
            let shot = h.paint();
            let ppp = h.pixels_per_point;
            let screen = h.view.ctx.content_rect();
            let mut chromatic = 0;
            for y in 0..12 {
                for x in 0..12 {
                    let at = egui::pos2(
                        scroll.left() + scroll.width() * (0.10 + 0.80 * x as f32 / 11.0),
                        scroll.top() + scroll.height() * (0.68 + 0.24 * y as f32 / 11.0),
                    );
                    let px = ((at.x - screen.left()) * ppp).floor() as usize;
                    let py = ((at.y - screen.top()) * ppp).floor() as usize;
                    assert!(px < shot.size[0] && py < shot.size[1]);
                    let c = shot[(px, py)];
                    let high = c.r().max(c.g()).max(c.b());
                    let low = c.r().min(c.g()).min(c.b());
                    chromatic += usize::from(high - low > 64);
                }
            }
            assert!(chromatic <= 4, "idle Archive detail leaks a colorful underlying picture ({chromatic}/144 sampled points)");
        }

        fn workspace_archive_roundtrip(h: &mut Headless, previous: &str, close_with_key: bool) {
            let before = (h.app.session.source, h.app.session.filter.clone(), h.app.session.sort, h.app.session.selection.clone(), h.app.ui.view);
            let physical = workspace_physical(h);
            let undo = h.app.session.undo.len();
            let journal = h.app.session.journal.clone();
            let run = h.app.run("cull.state", json!({})).unwrap();
            workspace_click(h, "archive:open");
            assert_eq!(h.app.ui.dialog, Some(Dialog::Archive));
            assert_archive_foreground(h, previous);
            assert_archive_pinned_sections(h, h.app.archive_ui.tab);
            // Visit all sections using their real pointer targets, then
            // return to idle Overview. No section selection may start a reader.
            for (tab, id, _) in TABS.into_iter().skip(1).chain(TABS.into_iter().take(1)) {
                workspace_click(h, id);
                assert_eq!(h.app.archive_ui.tab, tab);
                assert_archive_pinned_sections(h, tab);
                assert_archive_no_implicit_work(h);
            }
            assert_archive_opaque_detail(h);
            // These are real user keys; the native menu policy is separately
            // exercised by the existing full archive route-fence tests.
            workspace_key(h, "P", false);
            workspace_key(h, "X", false);
            workspace_key(h, "3", false);
            workspace_key(h, "A", true);
            assert_eq!(h.app.ui.dialog, Some(Dialog::Archive));
            assert_archive_no_implicit_work(h);
            if close_with_key {
                workspace_key(h, "Escape", false);
            } else {
                workspace_click(h, "button:dialogOk");
            }
            assert!(h.app.ui.dialog.is_none(), "real Back must dismiss Archive");
            assert_eq!(
                (h.app.session.source, h.app.session.filter.clone(), h.app.session.sort, h.app.session.selection.clone(), h.app.ui.view),
                before
            );
            assert_eq!(workspace_physical(h), physical);
            assert_eq!(h.app.session.journal, journal);
            assert_eq!(h.app.session.undo.len(), undo);
            let after = h.app.run("cull.state", json!({})).unwrap();
            for name in ["run", "photo", "place", "scope", "shown", "active"] {
                assert_eq!(after[name], run[name], "Archive changed the frozen Review {name}");
            }
            for name in ["picked", "rejected", "skipped"] {
                assert_eq!(after["counts"][name], run["counts"][name], "Archive changed a Review decision");
            }
            assert_archive_no_implicit_work(h);
        }

        #[test]
        fn archive_is_a_full_foreground_workspace_without_changing_prior_tasks_or_marks() {
            use crate::state::Workstation;
            let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("archive-foreground", 6, [640, 480]);
            let mut app = lib.on_disk_app();
            let mut ids = app.session.visible_cloned();
            ids.sort_unstable();
            app.run("library.select", json!({"ids":[ids[0]],"active":ids[0]})).unwrap();
            app.run("photo.flag", json!({"id":ids[1],"flag":"pick"})).unwrap();
            app.run("photo.flag", json!({"id":ids[2],"flag":"reject"})).unwrap();
            app.run("photo.rate", json!({"id":ids[3],"rating":3})).unwrap();
            app.ui.settings.gpu = false;
            let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
            h.view.ctx.enable_accesskit();
            h.app.run("view.theme", json!({"theme":"paper"})).unwrap();
            h.app.run("lens.grid", json!({})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            assert_eq!(h.app.ui.workstation(), Workstation::Library);
            workspace_archive_roundtrip(&mut h, "Library", false);

            h.size = egui::vec2(1100.0, 700.0);
            h.app.run("view.theme", json!({"theme":"charcoal"})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            workspace_click(&mut h, "lens:cull");
            workspace_click(&mut h, "cull:start");
            assert_eq!(h.app.ui.workstation(), Workstation::Review);
            workspace_archive_roundtrip(&mut h, "Review", true);

            workspace_click(&mut h, "lens:grid");
            h.size = egui::vec2(1025.0, 700.0);
            h.app.run("view.theme", json!({"theme":"paper"})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            workspace_click(&mut h, "workspace:develop");
            assert_eq!(h.app.ui.workstation(), Workstation::Develop);
            workspace_archive_roundtrip(&mut h, "Develop", false);
        }

        #[test]
        fn archive_foreground_refuses_an_underlying_press_held_across_entry() {
            use crate::state::Workstation;
            let lib = crate::tests::fixtures::SyntheticLibrary::new("archive-foreground-held");
            let mut h = Headless::new(lib.on_disk_app(), [1100.0, 700.0], 1.0);
            h.app.run("lens.grid", json!({})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            let physical = workspace_physical(&h);
            let selection = h.app.session.selection.clone();
            let at = archive_workspace_rect(&h, "workspace:develop").center();
            h.events.push(egui::Event::PointerMoved(at));
            h.step();
            h.events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            h.step();
            assert!(h.view.ctx.input(|i| i.pointer.any_down()));
            // Application command opens Archive while the old real raw press
            // is held. Paint the actual foreground before delivering release.
            h.app.run("archive.open", json!({})).unwrap();
            h.step();
            h.events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            h.step();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            assert_eq!(h.app.ui.dialog, Some(Dialog::Archive), "stale release must not activate the new foreground");
            assert_eq!(h.app.archive_ui.tab, Tab::Overview);
            assert_archive_no_implicit_work(&h);
            workspace_click(&mut h, "button:dialogOk");
            assert!(h.app.ui.dialog.is_none());
            assert_eq!(h.app.ui.workstation(), Workstation::Library);
            assert_eq!(h.app.session.selection, selection);
            assert_eq!(workspace_physical(&h), physical);
            workspace_click(&mut h, "workspace:develop");
            assert_eq!(h.app.ui.workstation(), Workstation::Develop, "fresh deliberate pointer still works");
        }

        /// The left pane is derived from the actual body and detail clipping geometry,
        /// not from a fictitious scroll registry entry or a presumed row placement.
        fn compact_archive_room(h: &Headless, sidebar: bool) -> egui::Rect {
            let body = archive_workspace_rect(h, "dialog:body");
            let detail = archive_workspace_rect(h, "archive:scrollRoom").intersect(body);
            if sidebar { egui::Rect::from_min_max(body.min, egui::pos2(detail.left() - 1.0, body.bottom())) } else { detail }
        }

        fn compact_archive_target_visible(h: &Headless, id: &str, room: egui::Rect) -> bool {
            let Some(rect) = crate::control::widget_rect(&h.app, id) else { return false };
            let hit = crate::control::widget_hit(&h.app, id);
            room.expand(1.0).contains_rect(rect)
                && hit.is_some_and(|h| h.enabled)
                && crate::control::widget_target_visible(&h.view.ctx, hit, rect.center())
        }

        /// Scroll either actual pane via the event path used by hosts. A genuinely
        /// clipped target is not considered visible just because it was laid out.
        fn compact_archive_reveal(h: &mut Headless, id: &str, sidebar: bool) {
            let wait = ARCHIVE_WORKSPACE_WAIT;
            for _ in 0..8 {
                let room = compact_archive_room(h, sidebar);
                assert!(room.is_positive(), "no usable Archive pane for {id}: {room:?}");
                if compact_archive_target_visible(h, id, room) {
                    return;
                }
                let target = archive_workspace_rect(h, id);
                // Wheel scrolling cannot fix horizontal overflow; fail explicitly.
                assert!(
                    target.left() >= room.left() - 1.0 && target.right() <= room.right() + 1.0,
                    "Archive control {id} extends beyond its pane: {target:?}, {room:?}"
                );
                let at = room.center();
                let r = h.request("ui.move", json!({"x":at.x,"y":at.y}), wait);
                assert_eq!(r["ok"], true, "actual scroll pointer for {id}: {r}");
                let dy = (room.center().y - target.center().y).clamp(-220.0, 220.0);
                let r = h.request("ui.scroll", json!({"dy":dy}), wait);
                assert_eq!(r["ok"], true, "actual wheel for {id}: {r}");
                // The engine's settle alone does not wait for smoothed wheel input.
                let mut last = archive_workspace_rect(h, id);
                let mut stable = 0;
                for _ in 0..120 {
                    h.step();
                    let current = archive_workspace_rect(h, id);
                    stable = if current == last && !h.view.ctx.input(|i| i.is_scrolling()) { stable + 1 } else { 0 };
                    last = current;
                    if stable >= 3 {
                        break;
                    }
                }
                assert!(stable >= 3, "wheel geometry never stabilized for {id}: {last:?}");
            }
            panic!("real Archive control {id} never became fully visible in its pane");
        }

        fn compact_archive_return(h: &Headless) -> egui::Rect {
            let content = h.view.ctx.content_rect();
            let foreground = archive_workspace_rect(h, "dialog:window");
            let return_rect = archive_workspace_rect(h, "button:dialogOk");
            let hit = crate::control::widget_hit(&h.app, "button:dialogOk").expect("actual Return control");
            assert!(
                content.contains_rect(return_rect)
                    && foreground.contains_rect(return_rect)
                    && hit.enabled
                    && hit.interact_rect.contains(return_rect.center())
                    && crate::control::widget_target_visible(&h.view.ctx, Some(hit), return_rect.center()),
                "compact Archive Return must stay reachable: {return_rect:?}, {hit:?}"
            );
            return_rect
        }

        fn compact_archive_cleanup_selected(h: &Headless) {
            let hit = crate::control::widget_hit(&h.app, "archive:cleanup").expect("actual Cleanup section");
            let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("actual AccessKit tree");
            let node = &tree.update().nodes.iter().find(|(id, _)| *id == hit.id.accesskit_id()).expect("visible accessible Cleanup node").1;
            assert!(node.label().is_some_and(|label| label.contains("Cleanup preview")), "{node:?}");
            assert!(
                node.is_selected() == Some(true) || node.toggled() == Some(egui::accesskit::Toggled::True),
                "the chosen compact Archive section must remain selected in AX: {node:?}"
            );
        }

        fn compact_archive_case(size: [f32; 2], pixels_per_point: f32) {
            use crate::state::Workstation;
            let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("archive-compact", 2, [320, 240]);
            let mut app = lib.on_disk_app();
            let ids = app.session.visible_cloned();
            app.run("library.select", json!({"ids":[ids[0]],"active":ids[0]})).unwrap();
            app.run("photo.flag", json!({"id":ids[1],"flag":"reject"})).unwrap();
            app.ui.settings.gpu = false;
            let mut h = Headless::new(app, size, pixels_per_point);
            h.view.ctx.enable_accesskit();
            h.app.run("lens.grid", json!({})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            let selection = h.app.session.selection.clone();
            let physical = workspace_physical(&h);
            let journal = h.app.session.journal.clone();
            let undo = h.app.session.undo.len();

            // Opening via the application command avoids requiring unrelated
            // shell toolbar controls to fit within this exceptionally small test viewport.
            h.app.run("archive.open", json!({})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            assert_eq!(h.app.ui.dialog, Some(Dialog::Archive));
            let return_before = compact_archive_return(&h);
            assert!(return_before.height() >= 32.0 && return_before.width() >= 32.0, "English Return fits the tiny logical viewport");
            assert_archive_return_caption(&h);

            compact_archive_reveal(&mut h, "archive:drives", true);
            workspace_click(&mut h, "archive:drives");
            let field_id = "archive:candidateRoot";
            compact_archive_reveal(&mut h, field_id, false);
            let field = archive_workspace_rect(&h, field_id);
            let detail = compact_archive_room(&h, false);
            assert!(
                detail.expand(1.0).contains_rect(field) && field.width() >= 96.0,
                "the path editor must have meaningful visible width in the small detail pane: {field:?}, {detail:?}"
            );
            workspace_click(&mut h, field_id);
            let draft = "/authored-test-only/not-an-existing-remount/long-directory-name-for-a-compact-path-field";
            let r = h.request("ui.text", json!({"text":draft}), ARCHIVE_WORKSPACE_WAIT);
            assert_eq!(r["ok"], true, "actual path typing: {r}");
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            assert_eq!(h.app.archive_ui.candidate, draft);
            assert_archive_no_implicit_work(&h);
            let field_before_nav = archive_workspace_rect(&h, field_id);

            // At the tall size this may already fit. At the shortest size use
            // actual wheel input to reach the clipped lower navigation row.
            compact_archive_reveal(&mut h, "archive:cleanup", true);
            assert_eq!(archive_workspace_rect(&h, field_id), field_before_nav, "scrolling navigation must not scroll the Drives detail",);
            assert_eq!(compact_archive_return(&h), return_before, "navigation scroll must not move Return");
            workspace_click(&mut h, "archive:cleanup");
            assert_eq!(h.app.archive_ui.tab, Tab::Cleanup);
            compact_archive_cleanup_selected(&h);
            assert_eq!(compact_archive_return(&h), return_before, "section switch must not move Return");
            assert_archive_no_implicit_work(&h);
            // A real Archive action is scroll-reachable, not merely registered.
            // Deliberately do not press it: tab navigation must not run cleanup.
            compact_archive_reveal(&mut h, "archive:previewRejected", false);
            assert_eq!(compact_archive_return(&h), return_before, "detail scroll must not move Return");
            assert_archive_return_caption(&h);
            assert_archive_no_implicit_work(&h);
            workspace_key(&mut h, "P", false);
            workspace_key(&mut h, "X", false);
            workspace_key(&mut h, "3", false);
            workspace_click(&mut h, "button:dialogOk");
            assert!(h.app.ui.dialog.is_none());
            assert_eq!(h.app.ui.workstation(), Workstation::Library);
            assert_eq!(h.app.session.selection, selection);
            assert_eq!(workspace_physical(&h), physical);
            assert_eq!(h.app.session.journal, journal);
            assert_eq!(h.app.session.undo.len(), undo);
            assert_archive_no_implicit_work(&h);
        }

        #[test]
        fn archive_compact_high_dpi_keeps_both_panes_and_the_return_action_reachable() {
            // Effective UI-point viewports that window placement explicitly
            // permits when a zoomed interface must fit a smaller screen.
            compact_archive_case([400.0, 300.0], 2.0);
            compact_archive_case([600.0, 400.0], 1.5);
        }

        /// Use the actual inherited scissor at every depth, not just the
        /// flattened shapes or the layout rectangle of the ScrollArea.
        fn archive_caption_shape(shape: &egui::Shape, inherited: egui::Rect, caption: &str) -> bool {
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
                egui::Shape::Vec(parts) => parts.iter().any(|part| archive_caption_shape(part, inherited, caption)),
                egui::Shape::PaintChunk(parts) => {
                    parts.iter().any(|part| archive_caption_shape(&part.shape, inherited.intersect(part.clip_rect), caption))
                }
                _ => false,
            }
        }

        fn archive_caption_painted(h: &Headless, room: egui::Rect, caption: &str) -> bool {
            h.view.shapes.iter().any(|part| archive_caption_shape(&part.shape, room.intersect(part.clip_rect), caption))
        }

        fn assert_archive_return_caption(h: &Headless) {
            assert_archive_control_caption(h, "button:dialogOk", archive_workspace_rect(h, "dialog:window"));
        }

        fn assert_archive_control_caption(h: &Headless, id: &str, room: egui::Rect) {
            let hit = crate::control::widget_hit(&h.app, id).expect("real registered action response");
            let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
            let node = &tree.update().nodes.iter().find(|(key, _)| *key == hit.id.accesskit_id()).expect("real accessible action").1;
            let label = node.label().expect("named action");
            let room = room.intersect(h.view.ctx.content_rect()).intersect(hit.interact_rect).intersect(archive_workspace_rect(h, id));
            assert!(archive_caption_painted(h, room, label), "full visible action caption {label}: {room:?}");
        }

        /// The two backup warnings must really be painted inside the first
        /// compact Overview viewport, not merely queued as clipped shapes.
        fn assert_archive_caveats_in_view(h: &Headless) {
            let room = archive_workspace_rect(h, "archive:scrollRoom").intersect(archive_workspace_rect(h, "dialog:body"));
            let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
            for caption in ["Does not include originals or sidecars.", "A catalog restore point is not an originals backup."] {
                assert!(archive_caption_painted(h, room, caption), "full visible backup caveat {caption}: {room:?}");
                assert!(
                    tree.update().nodes.iter().any(|(_, node)| node.label().or(node.value()) == Some(caption)
                        && node.bounds().is_some_and(|b| room
                            .contains_rect(egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))),
                    "visible accessible backup caveat {caption}"
                );
            }
        }

        #[test]
        fn archive_compact_overview_keeps_backup_caveats_and_real_return_in_view() {
            let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("archive-compact-caveats", 3, [640, 480]);
            let mut h = Headless::new(lib.on_disk_app(), [1025.0, 700.0], 1.0);
            h.view.ctx.enable_accesskit();
            h.app.run("lens.grid", json!({})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            let before = (h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone());
            let physical = workspace_physical(&h);
            let journal = h.app.session.journal.clone();
            let undo = h.app.session.undo.len();
            for (theme, width) in [("paper", 1025.0), ("charcoal", 1100.0), ("paper", 1440.0)] {
                h.size = egui::vec2(width, if width >= 1440.0 { 900.0 } else { 700.0 });
                h.app.run("view.theme", json!({"theme":theme})).unwrap();
                assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
                workspace_click(&mut h, "archive:open");
                assert_archive_foreground(&h, "Library");
                assert_archive_pinned_sections(&h, Tab::Overview);
                assert_archive_caveats_in_view(&h);
                assert_archive_no_implicit_work(&h);
                let back = compact_archive_return(&h);
                assert!(back.height() >= 32.0 && back.width() >= 32.0, "real Return target: {back:?}");
                assert_archive_return_caption(&h);
                let locations = archive_workspace_rect(&h, "archive:overviewLocations");
                let paths = archive_workspace_rect(&h, "archive:overviewPaths");
                assert!(locations.height() >= 44.0 && paths.height() >= 44.0 && locations.bottom() < paths.top());
                if width >= 1440.0 {
                    assert_wide_archive_reference(&h);
                }
                // Backups is only navigation; the return stays pinned.
                workspace_click(&mut h, "archive:overviewBackups");
                assert_eq!(h.app.archive_ui.tab, Tab::Backups);
                assert_eq!(compact_archive_return(&h), back);
                assert_archive_return_caption(&h);
                assert_archive_no_implicit_work(&h);
                workspace_click(&mut h, "archive:overview");
                assert_archive_caveats_in_view(&h);
                let hit = crate::control::widget_hit(&h.app, "button:dialogOk").unwrap();
                let at = egui::pos2(back.center().x, back.top() + 3.0);
                assert!(hit.interact_rect.contains(at) && crate::control::widget_target_visible(&h.view.ctx, Some(hit), at));
                if width == 1025.0 {
                    // Real click near the newly enlarged edge, not just a widget registry rectangle.
                    h.events.push(egui::Event::PointerMoved(at));
                    h.step();
                    backup_pointer(&mut h, at, true);
                    backup_pointer(&mut h, at, false);
                    assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
                } else if width == 1100.0 {
                    click_backup_ax(&mut h, hit.id.accesskit_id());
                } else {
                    workspace_key(&mut h, "Escape", false);
                }
                assert!(h.app.ui.dialog.is_none());
                assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
                assert_eq!(workspace_physical(&h), physical);
                assert_eq!(h.app.session.journal, journal);
                assert_eq!(h.app.session.undo.len(), undo);
                assert_archive_no_implicit_work(&h);
            }
        }

        #[test]
        fn archive_compact_overview_preserves_partial_evidence_and_narrow_navigation() {
            let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("archive-compact-caveat-fallback", 2, [320, 240]);
            let mut h = Headless::new(lib.on_disk_app(), [1025.0, 700.0], 1.0);
            h.view.ctx.enable_accesskit();
            h.app.run("archive.open", json!({})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            assert_archive_no_implicit_work(&h);
            let unknown = archive_workspace_rect(&h, "archive:overviewPaths");
            let revision = h.app.session.catalog.revision;
            // Synthetic bounded report, never a new live inventory.
            h.app.archive_ui.storage = Some(overview_report(
                json!({"total":{"photos":17,"distinctPaths":10},
                    "metadataInspection":{"supported":true,"totalPaths":10,"truncated":true,
                        "observed":{"paths":3,"foundPaths":1,"missingAtRecordedPath":1,"unverifiedRoot":0,"unreadable":1}}}),
                revision,
            ));
            h.step();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            let known = archive_workspace_rect(&h, "archive:overviewPaths");
            assert!(known.top() > unknown.top() + 16.0, "partial report restores the roomy status layout");
            let text = h.painted_text();
            assert!(text.iter().any(|s| s.contains("3 / 10 paths inspected")));
            assert!(text.iter().any(|s| s.contains("Partial inventory")));
            assert!(text.iter().any(|s| s.contains("Missing at path 1")));
            assert!(archive_workspace_rect(&h, "archive:overviewCoverage").is_positive());
            assert!(h.app.archive_ui.job.is_none() && h.app.archive_ui.health.is_none());
            h.app.archive_ui.storage = None;
            h.size = egui::vec2(740.0, 700.0);
            let r = h.request("ui.set", json!({"language":"de"}), ARCHIVE_WORKSPACE_WAIT);
            assert_eq!(r["ok"], true, "{r}");
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            let back = compact_archive_return(&h);
            assert_archive_return_caption(&h);
            for id in ["archive:overviewLocations", "archive:overviewPaths"] {
                compact_archive_reveal(&mut h, id, false);
                let room = compact_archive_room(&h, false);
                let action = archive_workspace_rect(&h, id);
                assert!(action.height() >= 34.0 && action.height() < 44.0, "stacked narrow action {id}: {action:?}");
                // Each action is genuinely below its content. Actual scrolling
                // may move its screen coordinates, so compare separate clips.
                assert!(room.contains_rect(action));
                assert_archive_control_caption(&h, id, room);
                assert_eq!(compact_archive_return(&h), back);
            }
            assert_archive_return_caption(&h);
            workspace_click(&mut h, "archive:overviewPaths");
            assert_eq!(h.app.archive_ui.tab, Tab::Storage);
            assert_archive_no_implicit_work(&h);
            workspace_click(&mut h, "button:dialogOk");
            assert!(h.app.ui.dialog.is_none());
        }

        #[test]
        fn archive_compact_return_retires_held_pointer_and_stale_other_route_ax() {
            let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("archive-compact-return-owner", 2, [320, 240]);
            let mut h = Headless::new(lib.on_disk_app(), [1025.0, 700.0], 1.0);
            h.view.ctx.enable_accesskit();
            h.app.run("lens.grid", json!({})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            let selection = h.app.session.selection.clone();
            let physical = workspace_physical(&h);
            let journal = h.app.session.journal.clone();
            workspace_click(&mut h, "archive:open");
            let first = crate::control::widget_hit(&h.app, "button:dialogOk").unwrap();
            let at = first.interact_rect.center();
            h.events.push(egui::Event::PointerMoved(at));
            h.step();
            backup_pointer(&mut h, at, true);
            assert!(h.view.ctx.input(|i| i.pointer.any_down()));
            h.app.run("view.back", json!({})).unwrap();
            h.step();
            assert!(h.app.ui.dialog.is_none());
            // Reopen through the actual command while the old Return press
            // remains held; release at the same screen point.
            h.app.run("archive.open", json!({})).unwrap();
            h.step();
            backup_pointer(&mut h, at, false);
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            assert_eq!(h.app.ui.dialog, Some(Dialog::Archive));
            assert_archive_no_implicit_work(&h);
            // An obsolete Archive Return AX action cannot dismiss a different
            // real modal. Same-kind close/reopen AX id ABA remains a separate
            // explicit baseline witness, not changed by this size-only patch.
            h.app.run("view.back", json!({})).unwrap();
            h.step();
            h.app.run("app.about", json!({})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            assert_eq!(h.app.ui.dialog, Some(Dialog::About));
            click_backup_ax(&mut h, first.id.accesskit_id());
            assert_eq!(h.app.ui.dialog, Some(Dialog::About));
            workspace_key(&mut h, "Escape", false);
            assert!(h.app.ui.dialog.is_none());
            workspace_click(&mut h, "archive:open");
            let back_id = crate::control::widget_hit(&h.app, "button:dialogOk").unwrap().id;
            // Native Tab traversal and the existing focused Enter behavior,
            // not a scripted direct focus injection.
            for _ in 0..32 {
                if h.view.ctx.memory(|m| m.focused()) == Some(back_id) {
                    break;
                }
                workspace_key(&mut h, "Tab", false);
            }
            assert_eq!(h.view.ctx.memory(|m| m.focused()), Some(back_id));
            workspace_key(&mut h, "Enter", false);
            assert!(h.app.ui.dialog.is_none());
            assert_eq!(h.app.session.selection, selection);
            assert_eq!(workspace_physical(&h), physical);
            assert_eq!(h.app.session.journal, journal);
            assert_archive_no_implicit_work(&h);
        }

        fn overview_root(root: &str, status: &str, paths: u64) -> Value {
            json!({"root":root,"status":status,"counts":{"distinctPaths":paths}})
        }
        fn overview_report(value: Value, revision: u64) -> Inventory {
            Inventory { value, revision }
        }

        #[test]
        fn archive_overview_projection_preserves_unknown_partial_and_overlapping_inventory() {
            let mut state = State { generation: Some(7), ..Default::default() };
            let empty = overview_facts(&state, 7, 9);
            assert_eq!(empty, OverviewFacts::default());
            // Root groups can contain the same path by different recorded root marks.
            // Their counts must not be added to manufacture a global path total.
            let volumes = vec![
                overview_root("/a", "online", 4),
                overview_root("/b", "offline", 2),
                overview_root("/c", "remounted", 2),
                overview_root("/d", "unknown", 6),
                overview_root("/e", "unavailable", 1),
                overview_root("Non-file source", "unknown", 0),
            ];
            state.drives = Some(overview_report(json!({"volumes":volumes,"inspected":false}), 9));
            let uninspected = overview_facts(&state, 7, 9);
            assert_eq!(uninspected.locations, Some(5));
            assert_eq!(uninspected.roots, None);
            assert_eq!(uninspected.recorded_paths, None);
            state.drives.as_mut().unwrap().value["inspected"] = json!(true);
            state.storage = Some(overview_report(
                json!({
                    "total":{"photos":17,"distinctPaths":10},
                    "metadataInspection":{"supported":true,"totalPaths":10,"truncated":true,
                        "observed":{"paths":3,"foundPaths":1,"missingAtRecordedPath":1,"unverifiedRoot":0,"unreadable":1}}
                }),
                9,
            ));
            let reading = overview_facts(&state, 7, 9);
            assert_eq!((reading.records, reading.recorded_paths, reading.locations), (Some(17), Some(10), Some(5)));
            assert_eq!(reading.roots, Some(RootFacts { matching: 1, displaced: 2, unresolved: 2 }));
            assert_eq!(reading.paths, Some(PathFacts { total: 10, visited: 3, found: 1, missing: 1, unresolved: 0, unreadable: 1 }));
            // A malformed, inconsistent, stale, or other-library report cannot
            // claim a health status, substitute zero, or supply a progress meter.
            state.storage.as_mut().unwrap().value["metadataInspection"]["observed"]["unreadable"] = json!(2);
            assert_eq!(overview_facts(&state, 7, 9).paths, None);
            state.storage.as_mut().unwrap().value["metadataInspection"]["observed"]["unreadable"] = json!(1);
            state.storage.as_mut().unwrap().value["metadataInspection"]["totalPaths"] = json!(20);
            assert_eq!(overview_facts(&state, 7, 9).paths, None);
            state.storage.as_mut().unwrap().value["total"]["distinctPaths"] = json!(18);
            let inconsistent = overview_facts(&state, 7, 9);
            assert_eq!((inconsistent.records, inconsistent.recorded_paths, inconsistent.paths), (None, None, None));
            state.drives.as_mut().unwrap().value["volumes"][0]["status"] = json!("unexpected");
            assert_eq!(overview_facts(&state, 7, 9).roots, None);
            let stale = overview_facts(&state, 7, 10);
            assert!(stale.stale);
            assert_eq!(stale.recorded_paths, None);
            assert_eq!(stale.locations, None);
            assert_eq!(stale.roots, None);
            assert_eq!(stale.paths, None);
            assert_eq!(overview_facts(&state, 8, 9), OverviewFacts::default());
        }

        #[test]
        fn archive_overview_only_uses_consistent_metadata_coverage() {
            let zero = json!({"metadataInspection":{"supported":true,"totalPaths":0,"truncated":false,
                "observed":{"paths":0,"foundPaths":0,"missingAtRecordedPath":0,"unverifiedRoot":0,"unreadable":0}}});
            assert_eq!(path_facts(&zero, Some(0)), Some(PathFacts { total: 0, visited: 0, found: 0, missing: 0, unresolved: 0, unreadable: 0 }));
            let unsupported = json!({"metadataInspection":{"supported":false,"totalPaths":0}});
            assert_eq!(path_facts(&unsupported, Some(0)), None);
            let incomplete = json!({"metadataInspection":{"supported":true,"totalPaths":10,"truncated":false,
                "observed":{"paths":3,"foundPaths":3,"missingAtRecordedPath":0,"unverifiedRoot":0,"unreadable":0}}});
            assert_eq!(path_facts(&incomplete, Some(10)), None);
        }

        #[test]
        fn archive_overview_backup_status_never_claims_an_originals_backup() {
            let mut state = State { generation: Some(7), ..Default::default() };
            assert_eq!(overview_backup(&state, 7), CatalogPoint::Unassessed);
            state.earlier = Some(json!([
                {"name":"broken-newer","at":300,"missing":1},
                {"name":"earlier","at":100,"missing":0},
                {"name":"local-point","at":200,"missing":0}
            ]));
            assert_eq!(overview_backup(&state, 7), CatalogPoint::Earlier(200));
            state.backup = Some(json!({"backup":{"point":"external-catalog-point","photos":17}}));
            assert_eq!(overview_backup(&state, 7), CatalogPoint::Backup("external-catalog-point", 17));
            assert_eq!(overview_backup(&state, 8), CatalogPoint::Unassessed);
            // A schedule timestamp and an unverified external list do not
            // substitute for a completed native backup result.
            state.backup = None;
            state.earlier = None;
            state.schedule = Some(json!({"schedule":{"lastSuccess":300}}));
            state.backups = Some(json!([{"name":"unverified","at":300,"missing":0}]));
            assert_eq!(overview_backup(&state, 7), CatalogPoint::Unassessed);
        }

        #[test]
        fn archive_overview_is_default_and_only_explicit_controls_start_existing_inventory() {
            let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("archive-overview", 2, [320, 240]);
            let mut h = Headless::new(lib.on_disk_app(), [1440.0, 900.0], 1.0);
            h.view.ctx.enable_accesskit();
            let physical = workspace_physical(&h);
            let selection = h.app.session.selection.clone();
            let journal = h.app.session.journal.clone();
            h.app.run("archive.open", json!({})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            assert_eq!(h.app.archive_ui.tab, Tab::Overview);
            assert!(h.painted_text().iter().any(|s| s == "Your archive"));
            assert!(h.painted_text().iter().any(|s| s == "Originals backup"));
            assert!(h.painted_text().iter().any(|s| s.contains("Not assessed")));
            assert_archive_no_implicit_work(&h);
            assert!(crate::control::widget_rect(&h.app, "archive:overviewRootCard").is_some());
            workspace_click(&mut h, "archive:overviewBackups");
            assert_eq!(h.app.archive_ui.tab, Tab::Backups);
            assert_archive_no_implicit_work(&h);
            workspace_click(&mut h, "archive:overview");
            assert_archive_no_implicit_work(&h);
            workspace_click(&mut h, "archive:overviewLoadCounts");
            assert!(h.step_until(ARCHIVE_WORKSPACE_WAIT, |h| h.app.archive_ui.storage.is_some()));
            let generation = h.app.session.library_generation();
            let revision = h.app.session.catalog.revision;
            let facts = overview_facts(&h.app.archive_ui, generation, revision);
            assert_eq!(facts.recorded_paths, Some(2));
            assert_eq!(facts.records, Some(2));
            assert_eq!(facts.paths, None);
            workspace_click(&mut h, "archive:overviewCheckLocations");
            assert!(h.step_until(ARCHIVE_WORKSPACE_WAIT, |h| h.app.archive_ui.drives.is_some()));
            assert_eq!(h.app.archive_ui.drives.as_ref().unwrap().value["inspected"], true);
            assert!(h.app.archive_ui.health.is_none() && h.app.archive_ui.backup.is_none());
            assert!(h.app.archive_ui.cleanup.is_none() && h.app.archive_ui.duplicates.is_none());
            assert_eq!(workspace_physical(&h), physical);
            assert_eq!(h.app.session.selection, selection);
            assert_eq!(h.app.session.journal, journal);
        }

        #[test]
        fn archive_overview_paints_actual_partial_coverage_without_claiming_full_health() {
            let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("archive-overview-partial", 2, [320, 240]);
            let mut h = Headless::new(lib.on_disk_app(), [1440.0, 900.0], 1.0);
            h.view.ctx.enable_accesskit();
            h.app.run("archive.open", json!({})).unwrap();
            assert!(h.settle(ARCHIVE_WORKSPACE_WAIT));
            let revision = h.app.session.catalog.revision;
            // Authored report shape, not a live drive claim. Existing worker
            // can supply this exact bounded metadata report.
            h.app.archive_ui.storage = Some(overview_report(
                json!({
                    "total":{"photos":17,"distinctPaths":10},
                    "metadataInspection":{"supported":true,"totalPaths":10,"truncated":true,
                        "observed":{"paths":3,"foundPaths":1,"missingAtRecordedPath":1,"unverifiedRoot":0,"unreadable":1}}
                }),
                revision,
            ));
            h.step();
            h.step();
            let texts = h.painted_text();
            assert!(texts.iter().any(|s| s.contains("3 / 10 paths inspected")), "{texts:?}");
            assert!(texts.iter().any(|s| s.contains("Partial inventory")), "{texts:?}");
            assert!(texts.iter().any(|s| s.contains("Originals backup")), "{texts:?}");
            assert!(crate::control::widget_rect(&h.app, "archive:overviewCoverage").is_some());
            assert!(h.app.archive_ui.job.is_none() && h.app.archive_ui.health.is_none());
        }

        #[test]
        fn archive_own_inventory_controls_remain_available_with_application_menus_blocked() {
            let lib = crate::tests::fixtures::SyntheticLibrary::with_photos("archive-owns-input", 2);
            let mut app = lib.on_disk_app();
            let ids = app.session.visible_cloned();
            app.run("library.select", json!({"ids":[ids[0]]})).unwrap();
            assert_eq!(app.session.selection.ids.len(), 1);
            let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
            let wait = std::time::Duration::from_secs(20);
            h.app.run("archive.open", json!({})).unwrap();
            assert!(h.step_until(wait, |h| crate::control::widget_rect(&h.app, "archive:drives").is_some()));
            workspace_click(&mut h, "archive:drives");
            assert!(h.step_until(wait, |h| crate::control::widget_rect(&h.app, "archive:refreshDrives").is_some()));
            assert_eq!(h.request("ui.clickWidget", json!({"id":"archive:refreshDrives"}), wait)["ok"], true);
            assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Archive)));
            assert!(h.step_until(wait, |h| h.app.archive_ui.drives.is_some()), "actual archive report must complete");
            assert_eq!(h.request("ui.clickWidget", json!({"id":"archive:duplicates"}), wait)["ok"], true);
            assert!(h.step_until(wait, |h| crate::control::widget_rect(&h.app, "archive:pairA").is_some()));
            let selected = h.app.session.selection.clone();
            assert_eq!(h.request("ui.clickWidget", json!({"id":"archive:pairA"}), wait)["ok"], true);
            assert_eq!(h.request("ui.text", json!({"text":"123"}), wait)["ok"], true);
            assert_eq!(h.app.archive_ui.pair_a, "123");
            assert_eq!(h.request("ui.key", json!({"key":"A","cmd":true}), wait)["ok"], true);
            assert_eq!(h.request("ui.text", json!({"text":"2"}), wait)["ok"], true);
            assert_eq!(h.app.archive_ui.pair_a, "2", "dialog text selection must replace the text");
            assert_eq!(h.app.session.selection, selected, "dialog text selection must not select library photos");
            assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Archive)));
        }

        #[test]
        fn archive_workspace_does_not_change_source_filter_lens_or_selection() {
            let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default()), [1300.0, 850.0], 1.0);
            let before = (h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone(), h.app.ui.view);
            h.app.run("archive.open", json!({})).unwrap();
            h.step();
            h.step();
            assert_eq!(h.app.ui.dialog, Some(Dialog::Archive));
            assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone(), h.app.ui.view), before);
            assert!(h.app.archive_ui.job.is_none());
            assert!(h.app.archive_ui.health.is_none());
        }

        #[test]
        fn fixture_archive_reports_unknown_allocation_and_non_executable_cleanup() {
            let tmp = tempfile::tempdir().unwrap();
            let mut session = lightcraft_engine::Session::new().with_fs();
            session.open_library(tmp.path().join("library"), false).unwrap();
            // Only a catalog record: no real original is created or opened.
            let mut photo = Photo::new(
                PhotoId(1),
                Source::File { path: tmp.path().join("fixture.jpg").to_string_lossy().into_owned() },
                "fixture.jpg",
                "JPEG",
                20,
                20,
                "fixture",
            );
            photo.file_size = 4096;
            photo.flag = Flag::Reject;
            session.commit("Synthetic archive fixture", Op::AddPhoto { photo: Box::new(photo) }).unwrap();
            let report =
                session.archive_inventory_job(ArchiveInventoryRequest::Storage { by: ArchiveStorageBy::Volume, inspect_paths: None }).unwrap()()
                    .unwrap();
            assert_eq!(report["total"]["recordedPathBytes"], 4096);
            assert!(report["physicalBytes"].is_null());
            assert!(report["reclaimableBytes"].is_null());
            let mut h = Headless::new(LightcraftApp::new(session, Services::default()), [1400.0, 900.0], 1.0);
            h.app.run("archive.open", json!({})).unwrap();
            h.step();
            h.step();
            h.app.archive_ui.tab = Tab::Cleanup;
            h.step();
            h.step();
            assert!(h.app.widgets.iter().any(|(id, _)| id == "archive:previewRejected"));
            let result = h.request("ui.clickWidget", json!({"id":"archive:previewRejected"}), Duration::from_secs(10));
            assert_eq!(result["ok"], true, "{result}");
            for _ in 0..200 {
                h.step();
                if h.app.archive_ui.cleanup.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let preview = h.app.archive_ui.cleanup.as_ref().expect("cleanup preview returned");
            assert_eq!(preview["executable"], false);
            assert!(preview["reclaimableBytes"].is_null());
            assert_eq!(h.app.session.catalog.photo(PhotoId(1)).unwrap().flag, Flag::Reject);
            assert!(!h.app.widgets.iter().any(|(id, _)| id == "archive:executeCleanup"));
        }

        #[cfg(target_os = "linux")]
        fn camera_fixture(path: &std::path::Path) -> Vec<u8> {
            let img = lightcraft_raster::Rgba8::from_fn(24, 16, |x, y| [(x * 9) as u8, (y * 12) as u8, 80, 255]);
            let bytes = lightcraft_engine::export::encode_image(
                &img,
                &lightcraft_engine::export::ExportOptions { format: lightcraft_engine::export::ExportFormat::Png, ..Default::default() },
            )
            .unwrap();
            std::fs::write(path, &bytes).unwrap();
            bytes
        }

        #[cfg(target_os = "linux")]
        fn reveal_archive_control(h: &mut Headless, id: &str) {
            use crate::control::{widget_hit, widget_rect, widget_target_visible};
            let t = Duration::from_secs(10);
            assert!(h.settle(t), "archive layout settles before locating {id}");
            let geometry = |h: &Headless| {
                let body = widget_rect(&h.app, "dialog:body").expect("actual dialog body");
                let room = widget_rect(&h.app, "archive:scrollRoom").expect("actual archive scroll viewport").intersect(body);
                let target = widget_rect(&h.app, id).expect("actual archive control is laid out");
                (room, target)
            };
            let visible = |h: &Headless, room: egui::Rect, target: egui::Rect| {
                room.contains(target.center()) && widget_target_visible(&h.view.ctx, widget_hit(&h.app, id), target.center())
            };
            for _ in 0..30 {
                // Headless::settle waits for work, not necessarily egui's
                // smoothed wheel delta or the dialog's new measured geometry.
                // Require the actual clip and control rect to settle, as well.
                let mut last = geometry(h);
                let mut stable = 0;
                for _ in 0..240 {
                    h.step();
                    let now = geometry(h);
                    stable = if now == last && !h.view.ctx.input(|i| i.is_scrolling()) { stable + 1 } else { 0 };
                    last = now;
                    if stable >= 3 {
                        break;
                    }
                }
                assert!(stable >= 3, "archive geometry for {id} did not settle: {last:?}");
                let (room, target) = last;
                if visible(h, room, target) {
                    // Let the real pointer reach the current target before
                    // resolving the click. The control protocol itself still
                    // refuses a stale, clipped, or covered press/release.
                    let at = target.center();
                    let r = h.request("ui.move", json!({"x":at.x,"y":at.y}), t);
                    assert_eq!(r["ok"], true, "archive pointer to {id}: {r}");
                    assert!(h.settle(t));
                    let (current_room, current_target) = geometry(h);
                    if (current_room, current_target) == (room, target)
                        && !h.view.ctx.input(|i| i.is_scrolling())
                        && visible(h, current_room, current_target)
                    {
                        return;
                    }
                    continue;
                }
                assert!(room.is_positive(), "archive must have a visible scroll viewport");
                let r = h.request("ui.move", json!({"x":room.center().x,"y":room.center().y}), t);
                assert_eq!(r["ok"], true, "archive scroll pointer for {id}: {r}");
                let dy = (room.center().y - target.center().y).clamp(-300.0, 300.0);
                let r = h.request("ui.scroll", json!({"dy":dy}), t);
                assert_eq!(r["ok"], true, "archive scroll for {id}: {r}");
                assert!(h.settle(t), "archive scroll settles before the next gesture");
            }
            panic!("archive control {id} never became visible");
        }

        #[cfg(target_os = "linux")]
        fn click_archive_control(h: &mut Headless, id: &str) {
            reveal_archive_control(h, id);
            let r = h.request("ui.clickWidget", json!({"id":id}), Duration::from_secs(10));
            assert_eq!(r["ok"], true, "{id}: {r}");
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn verified_backup_restore_receipt_survives_generation_change_but_not_a_library_switch() {
            let tmp = tempfile::tempdir().unwrap();
            let backup = tmp.path().join("backup");
            let source = tmp.path().join("source");
            let destination = tmp.path().join("destination");
            let camera = tmp.path().join("receipt.png");
            let _ = camera_fixture(&camera);
            let mut session = lightcraft_engine::Session::new().with_fs();
            session.open_library(&source, false).unwrap();
            session.execute("library.import", &json!({"paths":[camera],"mode":"add"})).unwrap();
            session.execute("library.xmpPreferences", &json!({"autoWrite":true})).unwrap();
            std::fs::create_dir(tmp.path().join("receipt.xmp")).unwrap();
            session.execute("photo.rate", &json!({"ids":[1],"rating":5})).unwrap();
            let result = session.execute("library.backupNow", &json!({"directory":backup})).unwrap();
            let point = result["backup"]["point"].as_str().unwrap().to_owned();
            assert_eq!(session.execute("library.retrySidecars", &json!({})).unwrap(), json!({"written":0,"waiting":1}));
            // Switching the still-live source session would retry its blocked
            // sidecar and correctly present a modal "XMP sidecars not written"
            // notice. This fixture represents a fresh destination opening an
            // external backup, not a user switching away from the live source.
            session.close_library().unwrap();
            drop(session);
            assert!(tmp.path().join("receipt.xmp").is_dir());
            let mut session = lightcraft_engine::Session::new().with_fs();
            session.open_library(&destination, false).unwrap();

            let mut h = Headless::new(LightcraftApp::new(session, Services::default()), [1100.0, 750.0], 1.0);
            h.app.run("archive.open", json!({})).unwrap();
            let t = Duration::from_secs(10);
            assert!(h.settle(t));
            assert!(!crate::panels::notices::blocks_input(&h.app), "fresh destination unexpectedly has a blocking notice: {:?}", h.app.notices);
            let r = h.request("ui.clickWidget", json!({"id":"archive:backups"}), t);
            assert_eq!(r["ok"], true, "archive:backups: {r}");
            click_archive_control(&mut h, "archive:backupFolder");
            let r = h.request("ui.text", json!({"text":backup.to_string_lossy()}), t);
            assert_eq!(r["ok"], true, "archive:backupFolder text: {r}");
            click_archive_control(&mut h, "archive:listBackups");
            click_archive_control(&mut h, &format!("archive:point:backup:{point}"));
            assert_eq!(h.app.archive_ui.point, point);
            assert!(h.app.archive_ui.point_external);
            click_archive_control(&mut h, "archive:previewPoint");
            h.step();
            h.step();
            assert_eq!(h.app.archive_ui.point_result.as_ref().unwrap()["pendingXmpInPoint"], 1);
            let generation = h.app.session.library_generation();
            click_archive_control(&mut h, "archive:restoreConfirm");
            click_archive_control(&mut h, "archive:restorePoint");
            h.step();
            h.step();
            assert_ne!(h.app.session.library_generation(), generation);
            assert_eq!(h.app.session.catalog.photo(PhotoId(1)).unwrap().rating, 5);
            assert_eq!(h.app.archive_ui.tab, Tab::Backups, "the result must stay visible after the expected generation change");
            assert!(h.app.archive_ui.point.is_empty() && h.app.archive_ui.point_result.is_none() && !h.app.archive_ui.restore_confirm);
            assert!(h.painted_text().iter().any(|line| line.contains("Retired pending automatic XMP requests from this point: 1")));

            // An unsuccessful new restore must not present the prior receipt as
            // this attempt's result. This fails during preflight, before changing
            // the library generation (so follow() cannot accidentally save us).
            let run_point_command = |h: &mut Headless, id, params: Value| {
                let mut state = std::mem::take(&mut h.app.archive_ui);
                state.command(&mut h.app, id, params, Slot::Point);
                h.app.archive_ui = state;
            };
            let restored_generation = h.app.session.library_generation();
            run_point_command(
                &mut h,
                "library.restoreBackup",
                json!({"directory":tmp.path().join("nonexistent-backup"),"point":point,"confirm":true}),
            );
            h.step();
            h.step();
            assert_eq!(h.app.session.library_generation(), restored_generation);
            assert!(h.app.archive_ui.error.is_some());
            assert!(h.app.archive_ui.restore_receipt.is_none());
            assert!(!h.painted_text().iter().any(|line| line.contains("Retired pending automatic XMP requests from this point")));

            // Starting a new point verification likewise dismisses an older
            // success receipt even if the point cannot be opened.
            let restore = json!({"directory":backup,"point":point,"confirm":true});
            run_point_command(&mut h, "library.restoreBackup", restore.clone());
            assert!(h.app.archive_ui.restore_receipt.is_some());
            let restored_generation = h.app.session.library_generation();
            run_point_command(&mut h, "library.verifyBackup", json!({"directory":backup,"point":"nonexistent-point.seg"}));
            assert_eq!(h.app.session.library_generation(), restored_generation);
            assert!(h.app.archive_ui.error.is_some());
            assert!(h.app.archive_ui.restore_receipt.is_none());

            // A later unrelated library generation must not inherit a successful receipt.
            run_point_command(&mut h, "library.restoreBackup", restore);
            assert!(h.app.archive_ui.restore_receipt.is_some());
            h.app.session.open_library(tmp.path().join("unrelated"), false).unwrap();
            h.step();
            h.step();
            assert!(!h.painted_text().iter().any(|line| line.contains("Retired pending automatic XMP requests from this point")));
        }

        #[cfg(target_os = "linux")]
        fn local_restore_receipt_fixture(root: &std::path::Path) -> (lightcraft_engine::Session, String) {
            let mut session = lightcraft_engine::Session::new().with_fs();
            session.open_library(root.join("library"), false).unwrap();
            session.execute("library.xmpPreferences", &json!({"autoWrite":false})).unwrap();
            session.execute("reads.pause", &json!({"on":true})).unwrap();
            for (id, name, flag, rating) in [(1, "early-a.png", Flag::Pick, 5), (2, "early-b.png", Flag::Reject, 1)] {
                let path = root.join(name);
                let _ = camera_fixture(&path);
                let mut photo =
                    Photo::new(PhotoId(id), Source::File { path: path.to_string_lossy().into_owned() }, name, "PNG", 24, 16, "2026-01-01");
                photo.flag = flag;
                photo.rating = rating;
                session.commit("Local historical receipt fixture", Op::AddPhoto { photo: Box::new(photo) }).unwrap();
            }
            session.execute("library.compact", &json!({})).unwrap();
            let points = session.execute("library.backupPoints", &json!({})).unwrap();
            let early: Vec<_> = points.as_array().unwrap().iter().filter(|p| p["photos"] == 2 && p["missing"] == 0).collect();
            assert_eq!(early.len(), 1, "unique two-record historical point: {points}");
            let early = early[0]["name"].as_str().unwrap().to_owned();

            session.execute("photo.flag", &json!({"ids":[1],"flag":"reject"})).unwrap();
            session.execute("photo.rate", &json!({"ids":[1],"rating":2})).unwrap();
            session.execute("photo.flag", &json!({"ids":[2],"flag":"pick"})).unwrap();
            session.execute("photo.rate", &json!({"ids":[2],"rating":4})).unwrap();
            let path = root.join("current-c.png");
            let _ = camera_fixture(&path);
            let mut photo =
                Photo::new(PhotoId(3), Source::File { path: path.to_string_lossy().into_owned() }, "current-c.png", "PNG", 24, 16, "2026-01-01");
            photo.flag = Flag::Pick;
            photo.rating = 3;
            session.commit("New current record", Op::AddPhoto { photo: Box::new(photo) }).unwrap();
            session.execute("library.select", &json!({"ids":[3]})).unwrap();
            assert!(session.selection.ids.contains(&PhotoId(3)), "the current selection actually names record C");
            session.execute("library.compact", &json!({})).unwrap();
            (session, early)
        }

        #[cfg(target_os = "linux")]
        fn assert_local_restore_marks(session: &lightcraft_engine::Session, rows: &[(u64, Flag, u64)]) {
            assert_eq!(session.catalog.len(), rows.len(), "exact restored record count");
            for (id, flag, rating) in rows {
                let photo = session.catalog.photo(PhotoId(*id)).expect("the exact authored record survives");
                assert_eq!((&photo.flag, photo.rating as u64), (flag, *rating), "independent marks of record {id}");
            }
            assert!(
                session.selection.ids.iter().all(|id| session.catalog.photo(*id).is_some()),
                "the selection may not refer to a record absent from the adopted catalog"
            );
        }

        #[cfg(target_os = "linux")]
        fn preview_local_restore_point(h: &mut Headless, point: &str, photos: usize) {
            let t = Duration::from_secs(10);
            if h.app.archive_ui.tab != Tab::Backups {
                let r = h.request("ui.clickWidget", json!({"id":"archive:backups"}), t);
                assert_eq!(r["ok"], true, "open real Backups section: {r}");
            }
            click_archive_control(h, "archive:listEarlier");
            click_archive_control(h, &format!("archive:point:local:{point}"));
            assert_eq!(h.app.archive_ui.point, point);
            assert!(!h.app.archive_ui.point_external);
            click_archive_control(h, "archive:previewPoint");
            h.step();
            h.step();
            assert_eq!(h.app.archive_ui.point_result.as_ref().unwrap()["photos"], photos);
            assert_eq!(h.app.archive_ui.tab, Tab::Backups, "preview remains in Backups");
            assert!(!h.app.archive_ui.restore_confirm);
            assert!(
                !crate::control::widget_hit(&h.app, "archive:restorePoint").expect("actual restore control").enabled,
                "preview alone cannot authorize replacement"
            );
        }

        #[cfg(target_os = "linux")]
        fn restore_local_point_after_preview(h: &mut Headless) {
            let generation = h.app.session.library_generation();
            click_archive_control(h, "archive:restoreConfirm");
            assert!(h.app.archive_ui.restore_confirm);
            click_archive_control(h, "archive:restorePoint");
            h.step();
            h.step();
            assert_ne!(h.app.session.library_generation(), generation, "actual local restore adopts a new generation");
            assert_eq!(h.app.ui.dialog, Some(Dialog::Archive), "successful restore must remain in Archive");
            assert_eq!(h.app.archive_ui.generation, Some(h.app.session.library_generation()));
        }

        #[cfg(target_os = "linux")]
        fn exact_local_kept_point(h: &mut Headless, photos: usize) -> String {
            let points = h.app.session.execute("library.backupPoints", &json!({})).unwrap();
            let kept: Vec<_> =
                points.as_array().unwrap().iter().filter(|p| p["photos"] == photos && p["missing"] == 0 && p["kept"] == true).collect();
            assert_eq!(kept.len(), 1, "exact pre-restore state is durably retained: {points}");
            kept[0]["name"].as_str().unwrap().to_owned()
        }

        #[cfg(target_os = "linux")]
        fn local_restore_visible_receipt(h: &mut Headless, records: usize, retained: &str) -> (bool, String) {
            let count = format!("Restored catalog records: {records}");
            let observe = |h: &Headless| {
                let text = h.painted_text().join("\n");
                // A list of historical points is not itself an acknowledgement.
                // The filename may itself contain "kept"; only surrounding
                // receipt text can establish the retained-state cue.
                let exact_retained = h.painted_text().iter().any(|line| {
                    let cue = line.replace(retained, "").to_lowercase();
                    line.contains(retained) && (cue.contains("retained") || cue.contains("kept"))
                });
                let visible = h.app.archive_ui.tab == Tab::Backups
                    && text.contains(&count)
                    && exact_retained
                    && crate::control::widget_hit(&h.app, "archive:listEarlier").is_some()
                    && !text.contains("Backup point verified.");
                (visible, text)
            };
            let first = observe(h);
            if !first.0 {
                return first;
            }
            // The immediate receipt must survive actually reaching the
            // next-step control through real scroll and visible geometry.
            let generation = h.app.session.library_generation();
            reveal_archive_control(h, "archive:listEarlier");
            assert_eq!(h.app.session.library_generation(), generation, "reaching the next step does not replace the catalog");
            let reachable = crate::control::widget_hit(&h.app, "archive:listEarlier").is_some_and(|hit| hit.enabled);
            let (still_visible, after) = observe(h);
            (reachable && still_visible, format!("Initial frame:\n{}\nAfter reaching earlier points:\n{after}", first.1))
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn previewing_a_local_point_leaves_current_records_and_generation_in_place() {
            let tmp = tempfile::tempdir().unwrap();
            let (session, early) = local_restore_receipt_fixture(tmp.path());
            let mut h = Headless::new(LightcraftApp::new(session, Services::default()), [1400.0, 900.0], 1.0);
            h.app.run("archive.open", json!({})).unwrap();
            assert!(h.settle(Duration::from_secs(10)));
            let generation = h.app.session.library_generation();
            preview_local_restore_point(&mut h, &early, 2);
            assert_eq!(h.app.session.library_generation(), generation, "preview does not replace the current catalog");
            assert!(h.app.session.selection.ids.contains(&PhotoId(3)));
            assert_local_restore_marks(&h.app.session, &[(1, Flag::Reject, 2), (2, Flag::Pick, 4), (3, Flag::Pick, 3)]);
            assert!(h.app.archive_ui.restore_receipt.is_none(), "a preview is not a restore receipt");
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn local_restore_receipt_names_the_exact_kept_catalog_and_survives_generation_change() {
            let tmp = tempfile::tempdir().unwrap();
            let (session, early) = local_restore_receipt_fixture(tmp.path());
            let mut h = Headless::new(LightcraftApp::new(session, Services::default()), [1400.0, 900.0], 1.0);
            h.app.run("archive.open", json!({})).unwrap();
            assert!(h.settle(Duration::from_secs(10)));
            assert_local_restore_marks(&h.app.session, &[(1, Flag::Reject, 2), (2, Flag::Pick, 4), (3, Flag::Pick, 3)]);

            preview_local_restore_point(&mut h, &early, 2);
            restore_local_point_after_preview(&mut h);
            assert_local_restore_marks(&h.app.session, &[(1, Flag::Pick, 5), (2, Flag::Reject, 1)]);
            assert!(h.app.session.catalog.photo(PhotoId(3)).is_none());
            let kept_current = exact_local_kept_point(&mut h, 3);
            let first = local_restore_visible_receipt(&mut h, 2, &kept_current);

            // Continue by the actual section navigation even when the first
            // receipt is missing. This lets a RED prove both restores succeed
            // semantically and demonstrates the exact retained point is usable.
            preview_local_restore_point(&mut h, &kept_current, 3);
            restore_local_point_after_preview(&mut h);
            assert_local_restore_marks(&h.app.session, &[(1, Flag::Reject, 2), (2, Flag::Pick, 4), (3, Flag::Pick, 3)]);
            let kept_early = exact_local_kept_point(&mut h, 2);
            assert_ne!(kept_early, kept_current);
            let second = local_restore_visible_receipt(&mut h, 3, &kept_early);

            // Neither receipt may leak into an unrelated library with a new
            // generation. Do this before the final semantic receipt assertions.
            h.app.session.open_library(tmp.path().join("unrelated"), false).unwrap();
            h.step();
            h.step();
            assert!(h.app.archive_ui.restore_receipt.is_none());
            assert!(
                !h.painted_text()
                    .iter()
                    .any(|line| line.contains("Restored catalog records") || line.contains(&kept_current) || line.contains(&kept_early))
            );

            assert!(
                first.0 && second.0,
                "both successful local restores must visibly acknowledge count and exact retained point:\nEARLY:\n{}\nCURRENT:\n{}",
                first.1,
                second.1
            );
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn replaced_copy_before_catalog_commit_cannot_acquire_quarantine_facts() {
            use lightcraft_engine::import::{ImportJob, ImportMode, ImportOptions, Organize, commit_prepared};
            let tmp = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(tmp.path()).unwrap().join("library");
            let mut session = lightcraft_engine::Session::new().with_fs();
            session.open_library(&root, false).unwrap();
            let camera = tmp.path().join("camera.png");
            let bytes = camera_fixture(&camera);
            let opts = ImportOptions { mode: ImportMode::Copy, organize: Organize::Flat, ..Default::default() };
            let mut job = ImportJob::new(&mut session, opts.clone()).unwrap();
            let prepared = job.prepare(&[camera.to_string_lossy().into_owned()], &std::sync::atomic::AtomicBool::new(false));
            let path = root.join("Originals/camera.png");
            assert!(path.is_file());
            std::fs::rename(&path, root.join("Originals/retained.png")).unwrap();
            std::fs::write(&path, vec![0_u8; bytes.len()]).unwrap();
            let report = commit_prepared(&mut session, &opts, job.now(), prepared).unwrap();
            // If the importer keeps the catalog entry, unknown identity stays unknown. Never invent
            // timestamp evidence from the replacement currently at the name.
            if let Some(id) = report.imported.first() {
                assert!(session.catalog.photo(PhotoId(*id)).unwrap().modified.is_none());
                session.execute("photo.flag", &json!({"ids":[id],"flag":"reject"})).unwrap();
                session.persist_if_dirty();
                session.flush_log().unwrap();
                let preview = session.execute("archive.cleanupPlan", &json!({"ids":[id]})).unwrap();
                assert!(session.execute("archive.prepareCleanup", &json!({"plan":preview["plan"],"confirm":true})).is_err());
            } else {
                assert!(!report.failed.is_empty(), "the import must actively refuse the replacement");
                assert_eq!(session.catalog.photos().count(), 0);
            }
            assert!(path.exists() && camera.exists() && root.join("Originals/retained.png").exists());
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn managed_quarantine_requires_visible_confirmation_after_preparation() {
            let tmp = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(tmp.path()).unwrap().join("library");
            let mut session = lightcraft_engine::Session::new().with_fs();
            session.open_library(&root, false).unwrap();
            let camera = tmp.path().join("camera.png");
            let bytes = camera_fixture(&camera);
            let report = session.execute("library.import", &json!({"paths":[camera],"mode":"copy","organize":"flat"})).unwrap();
            let ids = report["imported"].as_array().unwrap();
            assert_eq!(ids.len(), 1, "{report}");
            let id = ids[0].as_u64().unwrap();
            let photo = session.catalog.photo(PhotoId(id)).unwrap();
            let path = std::path::PathBuf::from(photo.library_file().unwrap());
            assert!(path.starts_with(root.join("Originals")));
            let meta = std::fs::metadata(&path).unwrap();
            assert_eq!(photo.file_size, meta.len());
            assert_eq!(photo.modified, i64::try_from(meta.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis()).ok());
            assert!(photo.modified.is_some(), "a qualified managed Copy records precise modification time");
            session.execute("photo.flag", &json!({"ids":[id],"flag":"reject"})).unwrap();
            session.persist_if_dirty();
            session.flush_log().unwrap();
            let mut h = Headless::new(LightcraftApp::new(session, Services::default()), [1600.0, 1100.0], 1.0);
            h.app.run("archive.open", json!({})).unwrap();
            h.step();
            h.step();
            h.app.archive_ui.tab = Tab::Cleanup;
            h.step();
            h.step();
            click_archive_control(&mut h, "archive:previewRejected");
            for _ in 0..200 {
                h.step();
                if h.app.archive_ui.cleanup.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(h.app.archive_ui.cleanup.is_some());
            assert!(path.exists() && camera.exists());
            h.step();
            click_archive_control(&mut h, "archive:prepareCleanup");
            h.step();
            h.step();
            assert!(h.app.archive_ui.prepared_cleanup.is_some(), "{:?}", h.app.archive_ui.error);
            assert!(path.exists() && camera.exists());
            assert!(!h.app.archive_ui.cleanup_confirm);
            // An attempted click while disabled cannot perform the move.
            reveal_archive_control(&mut h, "archive:executeCleanup");
            assert!(!crate::control::widget_hit(&h.app, "archive:executeCleanup").unwrap().enabled);
            click_archive_control(&mut h, "archive:executeCleanup");
            h.step();
            assert!(path.exists());
            click_archive_control(&mut h, "archive:cleanupConfirm");
            h.step();
            assert!(h.app.archive_ui.cleanup_confirm);
            click_archive_control(&mut h, "archive:executeCleanup");
            h.step();
            assert!(!path.exists(), "{:?}", h.app.archive_ui.error);
            assert!(camera.exists());
            assert!(!h.app.archive_ui.receipt_id.is_empty());
            assert!(!h.app.archive_ui.put_back_confirm);
            click_archive_control(&mut h, "archive:putBackConfirm");
            h.step();
            click_archive_control(&mut h, "archive:putBack");
            h.step();
            assert_eq!(std::fs::read(path).unwrap(), bytes);
            assert!(camera.exists());
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::{State, body, body_with_title, toolbar_status};

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(crate) struct State;
#[cfg(target_arch = "wasm32")]
pub(crate) fn body(_: &mut LightcraftApp, ui: &mut egui::Ui, _: f32) {
    ui.label(tr("Archive tools are available in the native desktop app."));
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn body_with_title(app: &mut LightcraftApp, ui: &mut egui::Ui, body_max: f32, _: Option<craft::ui::dialog::TitleSlot>) {
    body(app, ui, body_max);
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn toolbar_status(_: &LightcraftApp) -> Option<String> {
    None
}
