//! An opt-in schedule belongs to one native library and one previously verified backup
//! folder. A scheduled run never creates or chooses another destination. The persisted
//! retry lease prevents a crash or an unplugged drive from causing an immediate loop.
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lightcraft_catalog::{FsStore, Journal, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{backup, verify::locked_store};
use crate::{EngineError, Result, Session, ingest};

pub const FILE: &str = "catalog.backup-schedule.json";
const RETRY_SECONDS: i64 = 3600;

fn invalid(e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(e.to_string())
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs() as i64)
}

/// A path is not an identity. Require a durable platform volume identifier and a
/// directory's own identity, including its birth time, not its current device number.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct FolderLease {
    path: PathBuf,
    volume: String,
    inode: u64,
    born_secs: u64,
    born_nanos: u32,
}

impl FolderLease {
    #[cfg(unix)]
    fn read(path: &Path, disk: &dyn ingest::disk::Disk) -> Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path).map_err(invalid)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(invalid("scheduled backup needs a real directory"));
        }
        let born = meta.created().map_err(invalid)?.duration_since(UNIX_EPOCH).map_err(invalid)?;
        let volume = disk
            .mark(path)
            .filter(|mark| mark.starts_with("volume:"))
            .ok_or_else(|| invalid("this filesystem does not provide a durable volume identity; use manual backup"))?;
        Ok(Self {
            path: std::fs::canonicalize(path).map_err(invalid)?,
            volume,
            inode: meta.ino(),
            born_secs: born.as_secs(),
            born_nanos: born.subsec_nanos(),
        })
    }

    #[cfg(not(unix))]
    fn read(_: &Path, _: &dyn ingest::disk::Disk) -> Result<Self> {
        Err(invalid("scheduled backup directory identity is not yet supported on this platform; use manual backup"))
    }

    pub(super) fn check(&self, store: &FsStore, disk: &dyn ingest::disk::Disk) -> Result<()> {
        store.folder().check().map_err(invalid)?;
        self.check_path(store.dir(), disk)?;
        store.folder().check().map_err(invalid)
    }

    pub(super) fn check_path(&self, path: &Path, disk: &dyn ingest::disk::Disk) -> Result<()> {
        if Self::read(path, disk)? != *self {
            return Err(invalid("scheduled backup directory identity changed; reconfigure explicitly"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Schedule {
    version: u32,
    enabled: bool,
    source_id: String,
    source: FolderLease,
    target: FolderLease,
    interval_seconds: i64,
    next_due: i64,
    lease: Option<String>,
    last_success: Option<i64>,
    last_error: Option<String>,
}

impl Schedule {
    fn due(&self, at: i64) -> bool {
        self.enabled && at > 0 && at >= self.next_due
    }
    fn valid(&self) -> bool {
        self.version == 1
            && (3600..=31 * 86400).contains(&self.interval_seconds)
            && self.source_id.bytes().all(|b| b.is_ascii_hexdigit())
            && !self.source_id.is_empty()
            && self.source.path.is_absolute()
            && self.target.path.is_absolute()
            && !self.source.path.starts_with(&self.target.path)
            && !self.target.path.starts_with(&self.source.path)
            && self.source.volume.starts_with("volume:")
            && self.target.volume.starts_with("volume:")
            && self.next_due >= 0
    }
}

#[derive(Default)]
pub(crate) struct Runtime {
    generation: Option<u64>,
    config: Option<Schedule>,
    error: Option<String>,
}

fn read(store: &mut FsStore) -> Result<Option<Schedule>> {
    if store.len(FILE).map_err(invalid)?.is_some_and(|n| n > 64 << 10) {
        return Err(invalid("oversized backup schedule"));
    }
    let Some(bytes) = store.read(FILE).map_err(invalid)? else { return Ok(None) };
    if bytes.len() > 64 << 10 {
        return Err(invalid("oversized backup schedule"));
    }
    let config: Schedule = serde_json::from_slice(&bytes).map_err(invalid)?;
    if !config.valid() {
        return Err(invalid("unrecognized backup schedule"));
    }
    Ok(Some(config))
}

fn save(store: &mut FsStore, config: &Schedule) -> Result<()> {
    store.write_atomic(FILE, &serde_json::to_vec(config).map_err(invalid)?).map_err(invalid)
}

fn refresh(s: &mut Session) {
    let generation = s.library_generation();
    if s.archive_schedule.generation == Some(generation) {
        return;
    }
    let read = if s.library.as_ref().is_some_and(|l| l.on_disk) { locked_store(s).and_then(|mut store| read(&mut store)) } else { Ok(None) };
    s.archive_schedule = match read {
        Ok(config) => Runtime { generation: Some(generation), config, error: None },
        Err(e) => Runtime { generation: Some(generation), config: None, error: Some(e.to_string()) },
    };
}

pub fn state(s: &mut Session) -> Value {
    refresh(s);
    json!({"schedule":s.archive_schedule.config,"error":s.archive_schedule.error,"catalogOnly":true})
}

/// A schedule is offered only for an existing owned backup with an earlier point.
/// It is not itself a backup, and never runs immediately when created.
pub fn configure(s: &mut Session, directory: &Path, hours: u64) -> Result<Value> {
    if s.archive_backup.is_some() {
        return Err(invalid("finish the current backup before changing its schedule"));
    }
    let (source_path, source_id) = backup::source_identity_existing(s)?;
    let mut source = locked_store(s)?;
    let (mut target, _target_lock) = backup::open_target(directory, Some(&source_path), Some(&source_id), false)?;
    let point = Journal::points(&mut target)?
        .into_iter()
        .find(|point| point.missing == 0)
        .ok_or_else(|| invalid("make a successful manual backup before scheduling one"))?;
    let _verified = Journal::open_point(&mut target, &point.name, &std::sync::Arc::default())?;
    let disk = ingest::archive_disk(s);
    let source_lease = FolderLease::read(source.dir(), disk.as_ref())?;
    let target_lease = FolderLease::read(target.dir(), disk.as_ref())?;
    source_lease.check(&source, disk.as_ref())?;
    target_lease.check(&target, disk.as_ref())?;
    let interval_seconds = hours.checked_mul(3600).and_then(|n| i64::try_from(n).ok()).ok_or_else(|| invalid("backup interval is out of range"))?;
    let config = Schedule {
        version: 1,
        enabled: true,
        source_id,
        source: source_lease,
        target: target_lease,
        interval_seconds,
        next_due: now().saturating_add(interval_seconds),
        lease: None,
        last_success: None,
        last_error: None,
    };
    if !config.valid() {
        return Err(invalid("backup interval must be between 1 and 744 hours"));
    }
    save(&mut source, &config)?;
    s.archive_schedule = Runtime { generation: Some(s.library_generation()), config: Some(config), error: None };
    Ok(state(s))
}

pub fn disable(s: &mut Session) -> Result<Value> {
    refresh(s);
    let mut store = locked_store(s)?;
    if let Some(mut config) = read(&mut store)? {
        config.enabled = false;
        config.lease = None;
        save(&mut store, &config)?;
        s.archive_schedule.config = Some(config);
    }
    Ok(state(s))
}

#[derive(Clone)]
pub(super) struct Attempt {
    pub generation: u64,
    pub token: String,
    pub source_id: String,
    pub target: FolderLease,
}

/// Called on the session thread after a worker finishes. An older generation or
/// superseded/disabled lease cannot change the current schedule.
pub(super) fn finished(s: &mut Session, attempt: &Attempt, result: &Result<Value>) {
    if attempt.generation != s.library_generation() {
        return;
    }
    let updated = (|| -> Result<Option<Schedule>> {
        let mut store = locked_store(s)?;
        let Some(mut config) = read(&mut store)? else { return Ok(None) };
        if !config.enabled || config.lease.as_deref() != Some(attempt.token.as_str()) || config.source_id != attempt.source_id {
            return Ok(None);
        }
        config.lease = None;
        match result {
            Ok(report) => {
                config.last_success = Some(now());
                config.last_error = (report["backup"]["sourcePinReleaseUncertain"] == true)
                    .then(|| "Backup published; source pin cleanup uncertain. Inspect library.backupPins before any explicit release.".into());
                config.next_due = now().saturating_add(config.interval_seconds);
            }
            Err(e) => {
                config.last_error = Some(e.to_string());
                config.next_due = now().saturating_add(RETRY_SECONDS);
            }
        }
        save(&mut store, &config)?;
        Ok(Some(config))
    })();
    match updated {
        Ok(Some(config)) => {
            s.archive_schedule.config = Some(config);
            s.archive_schedule.error = None;
        }
        Ok(None) => {}
        Err(e) => {
            s.archive_schedule.error = Some(e.to_string());
            s.archive_schedule.config = None;
        }
    }
}

/// Invoked only by an ordinary interactive native frontend. No headless/MCP or
/// library-open hook starts a backup. The existing library lock and durable lease
/// prevent two workers or an automatic copy to a different disk at the same path.
pub fn tick(s: &mut Session) -> Option<Duration> {
    if s.archive_backup.as_ref().is_some_and(|worker| worker.scheduled()) {
        if let Err(e) = backup::backup_state(s, 0) {
            log::warn!("scheduled catalog backup: {e}");
        }
    }
    refresh(s);
    let config = s.archive_schedule.config.clone().filter(|c| c.enabled)?;
    let at = now();
    if !config.due(at) {
        return Some(Duration::from_secs(config.next_due.saturating_sub(at).clamp(1, 60) as u64));
    }
    if s.archive_backup.is_some() || s.interaction.is_some() {
        return Some(Duration::from_secs(15));
    }
    let begun = (|| -> Result<()> {
        let mut store = locked_store(s)?;
        let (source_path, source_id) = backup::source_identity_existing(s)?;
        if source_id != config.source_id || source_path != config.source.path {
            return Err(invalid("scheduled source library identity changed"));
        }
        let disk = ingest::archive_disk(s);
        config.source.check(&store, disk.as_ref())?;
        let token = super::verify::token();
        let mut leased = config.clone();
        leased.lease = Some(token.clone());
        leased.next_due = at.saturating_add(RETRY_SECONDS);
        save(&mut store, &leased)?;
        s.archive_schedule.config = Some(leased);
        let attempt = Attempt { generation: s.library_generation(), token, source_id, target: config.target.clone() };
        let result = backup::backup_scheduled(s, &config.target.path, attempt.clone());
        if result.is_err() {
            finished(s, &attempt, &result);
        }
        result.map(drop)
    })();
    if let Err(e) = begun {
        // Do not spin against a missing, replaced or failing source. Keep the
        // failure shown in state and require a re-open/reconfigure or later retry.
        s.archive_schedule.error = Some(e.to_string());
        if let Some(config) = &mut s.archive_schedule.config {
            config.next_due = at.saturating_add(RETRY_SECONDS);
        }
        log::warn!("scheduled catalog backup: {e}");
    }
    Some(Duration::from_secs(30))
}

impl Session {
    /// Only native interactive frame hosts should call this. It is inert until a
    /// destination and interval were explicitly saved by the person.
    pub fn poll_catalog_backup_schedule(&mut self) -> Option<Duration> {
        tick(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_and_failed_lease_does_not_run_immediately() {
        let folder = FolderLease { path: "/fixture/a".into(), volume: "volume:fixture".into(), inode: 10, born_secs: 1, born_nanos: 0 };
        let target = FolderLease { path: "/fixture/b".into(), inode: 11, ..folder.clone() };
        let mut config = Schedule {
            version: 1,
            enabled: false,
            source_id: "aa".into(),
            source: folder,
            target,
            interval_seconds: 3600,
            next_due: 100,
            lease: None,
            last_success: None,
            last_error: None,
        };
        assert!(!config.due(101));
        config.enabled = true;
        assert!(config.due(100));
        config.lease = Some("test".into());
        config.next_due = 100 + RETRY_SECONDS;
        assert!(!config.due(101));
        assert!(config.due(100 + RETRY_SECONDS));
        config.interval_seconds = 0;
        assert!(!config.valid());
    }
}
