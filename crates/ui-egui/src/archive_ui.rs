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

    #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
    enum Tab {
        #[default]
        Drives,
        Health,
        Storage,
        Duplicates,
        Backups,
        Cleanup,
    }
    const TABS: [(Tab, &str, &str); 6] = [
        (Tab::Drives, "archive:drives", "Drives"),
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
                tab: Tab::Drives,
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
    fn entry(ui: &mut egui::Ui, id: &str, label: &str, value: &mut String) -> bool {
        ui.horizontal(|ui| {
            let name = ui.label(tr(label));
            let response = ui.add(egui::TextEdit::singleline(value).id(egui::Id::unique(id)).desired_width(320.0)).labelled_by(name.id);
            register(ui, id, &response);
            response.changed() && !measuring(ui)
        })
        .inner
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
                Ok(result) if id == "library.restoreBackup" => {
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

    pub(crate) fn body(app: &mut LightcraftApp, ui: &mut egui::Ui, body_max: f32) {
        let mut state = std::mem::take(&mut app.archive_ui);
        let top = ui.cursor().top();
        if !measuring(ui) {
            state.follow(app.session.library_generation());
            state.poll_inventory(app, ui.ctx());
        }
        let native = app.session.library.as_ref().is_some_and(|l| l.on_disk);
        ui.horizontal_wrapped(|ui| {
            crate::widgets::announce_region(ui, egui::accesskit::Role::Toolbar, tr("Archive sections"));
            for (tab, id, label) in TABS {
                if tab_button(ui, id, label, state.tab == tab) {
                    state.tab = tab;
                }
            }
        });
        if !native {
            ui.label(tr("Archive tools require an open native library. The demo and browser libraries do not contain archive files."));
            app.archive_ui = state;
            return;
        }
        if state.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Archive inventory reader running"));
            });
        }
        if let Some(error) = &state.error {
            ui.label(error);
        }
        // Keep the informational receipt above the scroll area: after the old
        // point disappears the previous scroll offset must not hide the result.
        if state.tab == Tab::Backups
            && let Some(receipt) = &state.restore_receipt
        {
            crate::widgets::announce_live(&ui.label(format!("{}: {}", tr("Restored catalog records"), number(receipt, "photos"))));
            if let Some(count) = receipt["retiredPendingXmpFromPoint"].as_u64() {
                crate::widgets::announce_live(&ui.label(format!("{}: {count}", tr("Retired pending automatic XMP requests from this point"))));
            }
            ui.label(tr("Historical requests from the restored point are not replayed. Review metadata before explicitly writing sidecars."));
            ui.label(tr("The source review cursor is not restored. Destination preferences remain in effect."));
        }
        let selected: Vec<_> = app.session.selection.ids.iter().map(|id| id.0).collect();
        // Use the measured dialog body, not a fixed 420pt viewport on a large window.
        // Compact windows still scroll; expose only the actual viewport geometry to tests.
        let room = (body_max - (ui.cursor().top() - top) - 1.0).max(120.0);
        let scroll = egui::ScrollArea::vertical().max_height(room).show(ui, |ui| match state.tab {
            Tab::Drives => state.drives(ui, app.session.catalog.revision),
            Tab::Health => state.health(ui, &selected),
            Tab::Storage => state.storage(ui, app.session.catalog.revision),
            Tab::Duplicates => state.duplicates(ui),
            Tab::Backups => state.backups(ui),
            Tab::Cleanup => state.cleanup(ui, &selected),
        });
        if !measuring(ui) {
            crate::widgets::register_geometry(ui.ctx(), "archive:scrollRoom", scroll.inner_rect);
        }
        let action = scroll.inner;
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
pub(crate) use native::{State, body, toolbar_status};

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(crate) struct State;
#[cfg(target_arch = "wasm32")]
pub(crate) fn body(_: &mut LightcraftApp, ui: &mut egui::Ui, _: f32) {
    ui.label(tr("Archive tools are available in the native desktop app."));
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn toolbar_status(_: &LightcraftApp) -> Option<String> {
    None
}
