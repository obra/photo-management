//! Native, debounced run-only metadata writer. Catalog flags are never written here.
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use lightcraft_cull::run::{Saved, StateChange};
use serde::{Deserialize, Serialize};

const LIMIT: u64 = 128 * 1024 * 1024;
const ACTIVE: &str = "active.json";
const DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(Serialize, Deserialize, Debug)]
pub(super) struct Membership {
    pub serial: u64,
    pub name: String,
    pub source: String,
    pub partition: lightcraft_cull::stops::FrozenStops,
    /// Zero/missing denotes pre-receipt membership. Never invent an epoch on restore.
    #[serde(default)]
    pub partition_epoch: u64,
    /// Exact companion membership at freeze time; older paired runs must be
    /// restarted rather than guessing which originals they contained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair_scope: Option<super::PairScope>,
    /// Only an absent marker can denote a coherent pre-clock-protection sitting.
    #[serde(default, deserialize_with = "super::clock_basis::deserialize_marker", skip_serializing_if = "super::clock_basis::Marker::is_absent")]
    pub clock_guard_version: super::clock_basis::Marker,
}

#[derive(Serialize, Deserialize, Debug)]
pub(super) struct Checkpoint {
    pub serial: u64,
    #[serde(default)]
    pub partition_epoch: u64,
    /// Catalog journal sequence required by this cursor; old files lack it.
    #[serde(default)]
    pub catalog_sequence: Option<u64>,
    #[serde(default, deserialize_with = "super::exposure_variation::deserialize_envelope", skip_serializing_if = "Option::is_none")]
    pub exposure_guards: Option<super::exposure_variation::Envelope>,
    #[serde(
        default,
        deserialize_with = "super::clock_basis::deserialize_envelope",
        skip_serializing_if = "super::clock_basis::SavedEnvelope::is_absent"
    )]
    pub clock_guards: super::clock_basis::SavedEnvelope,
    pub position: Saved,
    pub plain: bool,
    #[serde(default)]
    pub pace: lightcraft_cull::backlog::Pace,
    #[serde(default)]
    pub taste: lightcraft_cull::taste::Taste,
}
impl Checkpoint {
    /// The cursor writer and catalog journal are independent, so a crash
    /// may leave the former ahead of a recovered (shorter) log. Do not let
    /// an absent flag operation look like completed work. Revisit the
    /// open photos from the beginning; the catalog alone owns marks.
    pub(super) fn recover_catalog(&mut self, recovered: u64) -> bool {
        if self.catalog_sequence.is_none_or(|needed| needed <= recovered) {
            return false;
        }
        self.catalog_sequence = Some(recovered);
        self.position.photo = None;
        self.position.near.clear();
        self.position.at_ms = None;
        self.position.scope = lightcraft_cull::run::Scope::Undecided;
        self.position.told = None;
        self.taste = Default::default();
        true
    }
}
fn members_file(serial: u64) -> String {
    format!("run-{serial}.members.json")
}
fn state_file(serial: u64) -> String {
    format!("run-{serial}.state.json")
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    // Library-owned files are not allowed to follow planted links or block
    // waiting for a writer on a FIFO. Use the catalog's existing safe open.
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    let file = lightcraft_catalog::safe_file::open_regular(path, &opts)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "cull run file is missing"))?;
    let bytes = lightcraft_catalog::safe_file::read_capped(file, LIMIT)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}
fn write<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    lightcraft_catalog::safe_file::write_atomic(path, &bytes)
}
fn require_dir(dir: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Ok(info) if !info.is_dir() || info.file_type().is_symlink() => Err(io::Error::other("cull-runs is not a regular directory")),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::create_dir(dir),
        Err(e) => Err(e),
    }
}

pub(super) fn load(dir: &Path) -> io::Result<Option<(Membership, Checkpoint)>> {
    let dir = dir.join(super::DIR);
    match std::fs::symlink_metadata(&dir) {
        Ok(info) if !info.is_dir() || info.file_type().is_symlink() => return Err(io::Error::other("cull-runs is not a regular directory")),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    let serial: u64 = match read(&dir.join(ACTIVE)) {
        Ok(serial) => serial,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let membership: Membership = read(&dir.join(members_file(serial)))?;
    let checkpoint: Checkpoint = read(&dir.join(state_file(serial)))?;
    if membership.serial != serial || checkpoint.serial != serial {
        return Err(io::Error::other("cull run metadata does not match its membership"));
    }
    Ok(Some((membership, checkpoint)))
}

#[derive(Debug)]
pub(super) struct GuardUpdate {
    pub catalog_sequence: Option<u64>,
    pub exposure_guards: super::exposure_variation::Envelope,
    pub clock_guards: super::clock_basis::Envelope,
}

#[derive(Debug)]
enum Message {
    Update {
        position: Box<Saved>,
        plain: bool,
        states: Vec<StateChange>,
        pace: lightcraft_cull::backlog::Pace,
        taste: Box<lightcraft_cull::taste::Taste>,
        guard: GuardUpdate,
    },
    Flush(mpsc::Sender<io::Result<()>>),
    Repartition(lightcraft_cull::stops::FrozenStops, u64),
}

#[derive(Debug)]
pub(super) struct Writer {
    tx: mpsc::Sender<Message>,
    problem: Arc<Mutex<Option<String>>>,
}

impl Writer {
    pub fn start(dir: &Path, membership: Membership, checkpoint: Checkpoint, create: bool) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let problem: Arc<Mutex<Option<String>>> = Default::default();
        let dir = dir.join(super::DIR);
        let worker_problem = Arc::clone(&problem);
        std::thread::Builder::new()
            .name("cull-run-writer".into())
            .spawn(move || Worker::new(dir, membership, checkpoint, create, worker_problem).serve(rx))?;
        Ok(Self { tx, problem })
    }
    pub fn update(
        &self,
        position: Saved,
        plain: bool,
        states: Vec<StateChange>,
        pace: lightcraft_cull::backlog::Pace,
        taste: lightcraft_cull::taste::Taste,
        guard: GuardUpdate,
    ) {
        if self.tx.send(Message::Update { position: Box::new(position), plain, states, pace, taste: Box::new(taste), guard }).is_err() {
            *self.problem.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some("cull run writer stopped".into());
        }
    }
    pub fn repartition(&self, partition: lightcraft_cull::stops::FrozenStops, epoch: u64) {
        if self.tx.send(Message::Repartition(partition, epoch)).is_err() {
            *self.problem.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some("cull run writer stopped".into());
        }
    }

    pub fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }
    pub fn flush(&self) -> io::Result<()> {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Message::Flush(tx)).map_err(io::Error::other)?;
        rx.recv_timeout(Duration::from_secs(3)).map_err(io::Error::other)?
    }
}
struct Worker {
    dir: PathBuf,
    membership: Membership,
    checkpoint: Checkpoint,
    seen: BTreeSet<u64>,
    skipped: BTreeSet<u64>,
    fresh: BTreeSet<u64>,
    board: BTreeSet<u64>,
    create: bool,
    repartitioned: bool,
    dirty: bool,
    problem: Arc<Mutex<Option<String>>>,
}
impl Worker {
    fn new(dir: PathBuf, membership: Membership, mut checkpoint: Checkpoint, create: bool, problem: Arc<Mutex<Option<String>>>) -> Self {
        // Hostile saved sets are range-encoded: examine only actual member IDs,
        // never expand untrusted ranges into potentially enormous allocations.
        let keys = membership.partition.keys();
        let collect = |set: &lightcraft_cull::Keys| keys.iter().copied().filter(|key| set.contains(*key)).collect();
        let seen = collect(&checkpoint.position.seen);
        let skipped = collect(&checkpoint.position.skipped);
        let fresh = collect(&checkpoint.position.fresh);
        let board = collect(&checkpoint.position.on_board);
        checkpoint.position.seen = Default::default();
        checkpoint.position.skipped = Default::default();
        checkpoint.position.fresh = Default::default();
        checkpoint.position.on_board = Default::default();
        Self { dir, membership, checkpoint, seen, skipped, fresh, board, create, repartitioned: false, dirty: create, problem }
    }
    fn save(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        require_dir(&self.dir)?;
        let serial = self.membership.serial;
        if self.create || self.repartitioned {
            write(&self.dir.join(members_file(serial)), &self.membership)?;
            self.repartitioned = false;
        }
        self.checkpoint.position.seen = self.seen.iter().copied().collect();
        self.checkpoint.position.skipped = self.skipped.iter().copied().collect();
        self.checkpoint.position.fresh = self.fresh.iter().copied().collect();
        self.checkpoint.position.on_board = self.board.iter().copied().collect();
        write(&self.dir.join(state_file(serial)), &self.checkpoint)?;
        if self.create {
            write(&self.dir.join(ACTIVE), &serial)?;
            self.create = false;
        }
        self.dirty = false;
        Ok(())
    }
    fn attempt(&mut self) -> io::Result<()> {
        let result = self.save();
        *self.problem.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = result.as_ref().err().map(ToString::to_string);
        result
    }
    fn update(
        &mut self,
        position: Saved,
        plain: bool,
        states: Vec<StateChange>,
        pace: lightcraft_cull::backlog::Pace,
        taste: lightcraft_cull::taste::Taste,
        guard: GuardUpdate,
    ) {
        self.checkpoint.catalog_sequence = guard.catalog_sequence;
        self.checkpoint.exposure_guards = Some(guard.exposure_guards);
        // On coherent legacy uptake write the membership marker first. If
        // the process stops before its matching state, restore fails closed.
        if self.membership.clock_guard_version != super::clock_basis::Marker::Version(super::clock_basis::VERSION) {
            self.membership.clock_guard_version = super::clock_basis::Marker::Version(super::clock_basis::VERSION);
            self.repartitioned = true;
        }
        self.checkpoint.clock_guards = super::clock_basis::SavedEnvelope::Valid(guard.clock_guards);
        self.checkpoint.pace = pace;
        self.checkpoint.taste = taste;
        self.checkpoint.position = position;
        self.checkpoint.plain = plain;
        fn set(set: &mut BTreeSet<u64>, key: u64, on: bool) {
            if on {
                set.insert(key);
            } else {
                set.remove(&key);
            }
        }
        for state in states {
            set(&mut self.seen, state.key, state.seen);
            set(&mut self.skipped, state.key, state.skipped);
            set(&mut self.fresh, state.key, state.fresh);
            set(&mut self.board, state.key, state.on_board);
        }
        self.dirty = true;
    }
    fn serve(mut self, rx: mpsc::Receiver<Message>) {
        let mut due = Instant::now();
        loop {
            if self.dirty && Instant::now() >= due {
                let _ = self.attempt();
                due = Instant::now() + DEBOUNCE;
            }
            let timeout = if self.dirty { due.saturating_duration_since(Instant::now()) } else { Duration::from_secs(60) };
            match rx.recv_timeout(timeout) {
                Ok(Message::Update { position, plain, states, pace, taste, guard }) => {
                    if !self.dirty {
                        due = Instant::now() + DEBOUNCE;
                    }
                    self.update(*position, plain, states, pace, *taste, guard);
                }
                Ok(Message::Repartition(partition, epoch)) => {
                    self.membership.partition = partition;
                    self.membership.partition_epoch = epoch;
                    self.checkpoint.partition_epoch = epoch;
                    self.checkpoint.exposure_guards = None; // no authority until matching update arrives
                    self.checkpoint.clock_guards = super::clock_basis::SavedEnvelope::Invalid;
                    self.repartitioned = true;
                    if !self.dirty {
                        due = Instant::now() + DEBOUNCE;
                    }
                    self.dirty = true;
                }
                Ok(Message::Flush(reply)) => {
                    let _ = reply.send(self.attempt());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = self.attempt();
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_planted_link_is_not_run_metadata() {
        let dir = crate::tests::TestDir::new("cull-planted-link");
        let actual = dir.join("actual.json");
        std::fs::write(&actual, b"42").unwrap();
        let link = dir.join("active.json");
        std::os::unix::fs::symlink(&actual, &link).unwrap();
        assert!(read::<u64>(&link).is_err());
        assert_eq!(read::<u64>(&actual).unwrap(), 42);
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_never_waits_for_a_writer_when_opening_a_run() {
        let dir = crate::tests::TestDir::new("cull-fifo");
        let fifo = dir.join("active.json");
        if !std::process::Command::new("mkfifo").arg(&fifo).status().is_ok_and(|s| s.success()) {
            lightcraft_testkit::skip!(System, "no mkfifo");
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(read::<u64>(&fifo).is_err());
        });
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap());
    }

    #[test]
    fn cursor_ahead_of_recovered_catalog_restarts_undecided() {
        use lightcraft_cull::run::Scope;
        let saved = Saved {
            photo: Some(72),
            near: vec![71, 73],
            at_ms: Some(100),
            scope: Scope::Picks,
            told: Some(0),
            skipped: [71].into_iter().collect(),
            seen: [71].into_iter().collect(),
            ..Default::default()
        };
        let mut checkpoint = Checkpoint {
            serial: 1,
            partition_epoch: 0,
            position: saved.clone(),
            plain: false,
            pace: Default::default(),
            taste: Default::default(),
            catalog_sequence: Some(12),
            exposure_guards: None,
            clock_guards: super::super::clock_basis::SavedEnvelope::Absent,
        };
        assert!(!checkpoint.recover_catalog(12));
        assert_eq!(checkpoint.position, saved);
        assert!(checkpoint.recover_catalog(11));
        assert_eq!(checkpoint.position.photo, None);
        assert!(checkpoint.position.near.is_empty());
        assert_eq!(checkpoint.position.scope, Scope::Undecided);
        assert_eq!(checkpoint.position.told, None);
        assert!(checkpoint.position.skipped.contains(71));
        assert!(checkpoint.position.seen.contains(71));
        assert_eq!(checkpoint.catalog_sequence, Some(11));
    }

    #[test]
    fn malformed_optional_guard_preserves_other_checkpoint_fields_and_caps_storage_during_decode() {
        use serde_json::json;
        let saved = Saved { photo: Some(72), ..Default::default() };
        let checkpoint = Checkpoint {
            serial: 7,
            partition_epoch: 2,
            position: saved.clone(),
            plain: false,
            pace: Default::default(),
            taste: Default::default(),
            catalog_sequence: Some(17),
            exposure_guards: None,
            clock_guards: super::super::clock_basis::SavedEnvelope::Absent,
        };
        let mut value = serde_json::to_value(&checkpoint).unwrap();
        let good = json!({"version":1,"partition_epoch":2,"trios":[[1,2,3]],"uncertain":false,"legacy_reauth":false});
        value["exposure_guards"] = good.clone();
        let loaded: Checkpoint = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(loaded.exposure_guards.unwrap().trios, vec![[1, 2, 3]]);
        let cases = [
            json!(false),
            json!("not an envelope"),
            json!([1, 2, 3]),
            json!({"version":1,"partition_epoch":2,"trios":"bad","uncertain":false}),
            json!({"version":1,"partition_epoch":2,"trios":[[1,"bad",3]],"uncertain":false}),
            json!({"version":1,"partition_epoch":2,"trios":[[1,2]],"uncertain":false}),
            json!({"version":1,"partition_epoch":2,"trios":[[1,2,3,4]],"uncertain":false}),
            json!({"version":1,"partition_epoch":2,"trios":[[1,2,3],{"a":[{"b":null}]}],"uncertain":false}),
            json!({"version":1,"partition_epoch":2,"trios":[[-1,2,3]],"uncertain":false}),
            json!({"version":1,"partition_epoch":2,"trios":[[1,2,3]],"uncertain":"bad"}),
            json!({"version":1,"partition_epoch":2,"trios":vec![[1,2,3];4097],"uncertain":false}),
        ];
        for mut guard in cases {
            if let Some(object) = guard.as_object_mut() {
                object.insert("legacy_reauth".into(), json!(false));
            }
            value["exposure_guards"] = guard;
            // Use actual streaming JSON deserializer, not Value's visitor.
            let loaded: Checkpoint = serde_json::from_slice(&serde_json::to_vec(&value).unwrap()).unwrap();
            assert!(loaded.exposure_guards.is_none());
            assert_eq!(loaded.serial, 7);
            assert_eq!(loaded.partition_epoch, 2);
            assert_eq!(loaded.catalog_sequence, Some(17));
            assert_eq!(loaded.position, saved);
        }
        value["exposure_guards"] = json!({"version":1,"partition_epoch":2,"trios":vec![[1,2,3];4096],"uncertain":false,"legacy_reauth":false});
        let loaded: Checkpoint = serde_json::from_slice(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(loaded.exposure_guards.unwrap().trios.len(), 4096);
        // Invalid whole JSON, including truncated field, remains an actual
        // checkpoint parse failure, not a guessed valid cursor.
        assert!(serde_json::from_str::<Checkpoint>("{\"serial\":7,\"exposure_guards\":{").is_err());
        let base = serde_json::to_string(&checkpoint).unwrap();
        let raw_prefix = base.strip_suffix('}').unwrap();
        // The derived outer Checkpoint rejects duplicate top-level keys;
        // serde_json without arbitrary_precision rejects 1e999 before the
        // optional number visitor. Neither is a trustworthy saved envelope.
        let duplicate = format!("{}{}{}", raw_prefix, r#","exposure_guards":null,"exposure_guards":null"#, "}");
        let overflow = format!(
            "{}{}{}",
            raw_prefix, r#","exposure_guards":{"version":1e999,"partition_epoch":2,"trios":[],"uncertain":false,"legacy_reauth":false}"#, "}"
        );
        assert!(serde_json::from_str::<Checkpoint>(&duplicate).is_err());
        assert!(serde_json::from_str::<Checkpoint>(&overflow).is_err());
    }
}
