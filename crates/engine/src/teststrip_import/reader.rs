//! Read-only, bounded reader of the older Swift Teststrip SQLite catalog.
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::lightroom_sqlite::{Database, FileSource, Value as Sql};
use serde::Deserialize;
use serde_json::Value;

const MAX_WAL: u64 = 512 << 20;
const MAX_STRING: usize = 1 << 20;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Metadata {
    pub rating: Option<u8>,
    pub flag: Option<String>,
    pub color_label: Option<String>,
    pub keywords: Vec<String>,
    pub caption: Option<String>,
    pub creator: Option<String>,
    pub copyright: Option<String>,
    ai_unconfirmed_fields: HashSet<String>,
    ai_unconfirmed_keywords: HashSet<String>,
}
impl Metadata {
    fn confirm(mut self) -> Self {
        if self.ai_unconfirmed_fields.contains("rating") {
            self.rating = None;
        }
        if self.ai_unconfirmed_fields.contains("flag") {
            self.flag = None;
        }
        if self.ai_unconfirmed_fields.contains("caption") {
            self.caption = None;
        }
        self.keywords.retain(|k| !self.ai_unconfirmed_keywords.contains(k));
        self
    }
}

#[derive(Clone, Debug)]
pub(super) struct Asset {
    pub id: String,
    pub path: String,
    pub quick: Option<String>,
    pub bond: Option<String>,
    pub imported: Option<String>,
    pub rotation: Option<i32>,
    pub metadata: Metadata,
}
#[derive(Clone, Debug)]
pub(super) struct Set {
    pub id: String,
    pub name: String,
    pub membership: Value,
}
#[derive(Default)]
pub(super) struct OldCatalog {
    pub assets: Vec<Asset>,
    pub people: HashMap<String, String>,
    pub members: HashMap<String, Vec<String>>,
    pub sets: Vec<Set>,
    pub warnings: Vec<String>,
    pub batches: Vec<(String, String, Vec<String>)>,
}

type Stamp = Option<(u64, Option<std::time::SystemTime>)>;

struct Snapshot {
    db: Database,
    wal_path: PathBuf,
    wal_stamp: Stamp,
}
fn stamp(path: &Path) -> Result<Stamp, String> {
    match std::fs::metadata(path) {
        Ok(m) => {
            if !m.is_file() {
                return Err("catalog WAL must be a regular file".into());
            }
            Ok(Some((m.len(), m.modified().ok())))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}
impl Snapshot {
    fn open(path: &Path) -> Result<Self, String> {
        let mut wal_path = path.as_os_str().to_os_string();
        wal_path.push("-wal");
        let wal_path = PathBuf::from(wal_path);
        let wal_stamp = stamp(&wal_path)?;
        let main = FileSource::open(path)?;
        let mut wal = Vec::new();
        if let Some((size, _)) = wal_stamp {
            if size > MAX_WAL {
                return Err("old catalog WAL exceeds 512 MiB; close the old app and retry".into());
            }
            let file = crate::read_file::open_for_read(&wal_path).map_err(|e| e.to_string())?;
            file.take(MAX_WAL + 1).read_to_end(&mut wal).map_err(|e| e.to_string())?;
            if wal.len() as u64 > MAX_WAL {
                return Err("old catalog WAL grew beyond the read limit".into());
            }
        }
        let committed = craft_sqlite::wal::committed_prefix_len(main.header(), &wal).map_err(String::from)?;
        let db = Database::open_file_with_wal(main, &wal[..committed])?;
        let snapshot = Self { db, wal_path, wal_stamp };
        snapshot.recheck()?;
        Ok(snapshot)
    }
    fn recheck(&self) -> Result<(), String> {
        self.db.ensure_unchanged().map_err(|_| "old catalog changed while reading; close Teststrip and retry".to_string())?;
        if stamp(&self.wal_path)? != self.wal_stamp {
            return Err("old catalog WAL changed while reading; close Teststrip and retry".into());
        }
        Ok(())
    }
    fn table(&self, name: &str, required: bool) -> Result<Table, String> {
        let Some(table) = self.db.live_tables()?.into_iter().find(|table| table.name == name) else {
            return if required { Err(format!("not an old Teststrip catalog: missing {name}")) } else { Ok(Table::default()) };
        };
        let columns = table.column_names.ok_or_else(|| format!("cannot read {name} columns"))?;
        let rows = self.db.read_table(table.rootpage, columns.len())?;
        Ok(Table { columns, rows })
    }
}
#[derive(Default)]
struct Table {
    columns: Vec<String>,
    rows: Vec<crate::lightroom_sqlite::Record>,
}
impl Table {
    fn value<'a>(&self, row: &'a crate::lightroom_sqlite::Record, name: &str) -> Option<&'a Sql> {
        row.values.get(self.columns.iter().position(|c| c == name)?)
    }
    fn text<'a>(&self, row: &'a crate::lightroom_sqlite::Record, name: &str) -> Option<&'a str> {
        match self.value(row, name)? {
            Sql::Text(text) if text.len() <= MAX_STRING => Some(text),
            _ => None,
        }
    }
    fn timestamp(&self, row: &crate::lightroom_sqlite::Record, name: &str) -> Option<String> {
        let seconds = match self.value(row, name)? {
            Sql::Real(v) => *v,
            Sql::Integer(v) => *v as f64,
            _ => return None,
        };
        if !seconds.is_finite() || seconds.abs() > 253_402_300_799.0 {
            return None;
        }
        chrono::DateTime::from_timestamp_millis((seconds * 1000.0) as i64).map(|date| date.format("%Y-%m-%dT%H:%M:%S").to_string())
    }
}
fn id(text: &str) -> bool {
    !text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control)
}
fn label(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= 200 && !text.chars().any(char::is_control)
}

pub(super) fn read(path: &Path) -> Result<OldCatalog, String> {
    let snapshot = Snapshot::open(path)?;
    let mut out = OldCatalog::default();
    let assets = snapshot.table("assets", true)?;
    for required in ["id", "original_path", "metadata_json"] {
        if !assets.columns.iter().any(|c| c == required) {
            return Err(format!("not an old Teststrip assets table: missing {required}"));
        }
    }
    let mut seen = HashSet::new();
    for row in &assets.rows {
        let Some((asset_id, path)) = assets.text(row, "id").zip(assets.text(row, "original_path")) else {
            out.warnings.push("asset without a text id or original path skipped".into());
            continue;
        };
        if !id(asset_id) || !seen.insert(asset_id.to_owned()) {
            out.warnings.push("invalid or duplicate asset id skipped".into());
            continue;
        }
        if !Path::new(path).is_absolute() || path.contains('\0') || !crate::open_path::is_media(Path::new(path)) {
            out.warnings.push(format!("asset {asset_id}: non-media or non-absolute path skipped"));
            continue;
        }
        let metadata = match assets.text(row, "metadata_json").and_then(|text| serde_json::from_str::<Metadata>(text).ok()) {
            Some(meta) => meta.confirm(),
            None => {
                out.warnings.push(format!("asset {asset_id}: invalid metadata skipped, including any unconfirmed labels"));
                continue;
            }
        };
        let fingerprint = assets.text(row, "fingerprint_json").and_then(|v| serde_json::from_str::<Value>(v).ok());
        let quick = assets
            .text(row, "content_hash")
            .filter(|s| !s.is_empty())
            .or_else(|| fingerprint.as_ref()?.get("contentHash")?.as_str())
            .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase);
        let rotation = assets
            .text(row, "technical_metadata_json")
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| v.get("rotation").and_then(Value::as_i64))
            .and_then(|r| i32::try_from(r).ok())
            .filter(|r| r.rem_euclid(90) == 0)
            .map(|r| r.rem_euclid(360));
        out.assets.push(Asset {
            id: asset_id.to_owned(),
            path: path.to_owned(),
            metadata,
            quick,
            rotation,
            bond: assets.text(row, "bonded_to_asset_id").filter(|v| id(v)).map(str::to_owned),
            imported: assets.timestamp(row, "created_at"),
        });
    }
    let people = snapshot.table("people", false)?;
    for row in &people.rows {
        if let Some((person, name)) = people.text(row, "id").zip(people.text(row, "name"))
            && id(person)
            && label(name)
        {
            out.people.entry(person.to_owned()).or_insert_with(|| name.trim().to_owned());
        }
    }
    let people_assets = snapshot.table("person_assets", false)?;
    // Older migrations had only user links; later ones add an origin column
    // explicitly distinguishing user-confirmed from AI proposals. A present
    // origin must be user, never infer confirmation from an AI face row.
    let person_faces = snapshot.table("person_faces", false)?;
    for table in [&people_assets, &person_faces] {
        let origin_stated = table.columns.iter().any(|c| c == "origin");
        for row in &table.rows {
            if origin_stated && table.text(row, "origin") != Some("user") {
                continue;
            }
            if let Some((person, asset)) = table.text(row, "person_id").zip(table.text(row, "asset_id"))
                && out.people.contains_key(person)
                && seen.contains(asset)
            {
                let members = out.members.entry(asset.to_owned()).or_default();
                if !members.iter().any(|m| m == person) {
                    members.push(person.to_owned());
                }
            }
        }
    }
    let sets = snapshot.table("asset_sets", false)?;
    let mut sets_seen = HashSet::new();
    for row in &sets.rows {
        if let Some((set_id, name)) = sets.text(row, "id").zip(sets.text(row, "name"))
            && id(set_id)
            && label(name)
            && sets_seen.insert(set_id.to_owned())
            && let Some(membership) = sets.text(row, "membership_json").and_then(|text| serde_json::from_str::<Value>(text).ok())
        {
            out.sets.push(Set { id: set_id.to_owned(), name: name.trim().to_owned(), membership });
        }
    }
    let sessions = snapshot.table("work_sessions", false)?;
    for row in &sessions.rows {
        if sessions.text(row, "kind") != Some("ingest") {
            continue;
        }
        if let Some((session_id, title)) = sessions.text(row, "id").zip(sessions.text(row, "title"))
            && id(session_id)
            && label(title)
            && let Some(values) = sessions.text(row, "output_set_ids_json").and_then(|v| serde_json::from_str::<Vec<Value>>(v).ok())
        {
            let sets = values.iter().filter_map(|v| v.as_str().or_else(|| v.get("rawValue").and_then(Value::as_str))).map(str::to_owned).collect();
            out.batches.push((session_id.to_owned(), title.to_owned(), sets));
        }
    }
    snapshot.recheck()?;
    Ok(out)
}
