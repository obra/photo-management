//! Explicit preview/apply entry point for a legacy Teststrip SQLite catalog.
use super::{CommandSpec, cmd};
use crate::{Result, Session};
use serde_json::Value;

const C: &str = "library.importTeststrip";
#[cfg(not(target_arch = "wasm32"))]
fn run(s: &mut Session, p: &Value) -> Result<Value> {
    use std::path::PathBuf;
    let fields = p.as_object().ok_or_else(|| super::bad(C, "parameters must be an object"))?;
    if let Some(key) = fields.keys().find(|key| !matches!(key.as_str(), "path" | "preview" | "updateExisting" | "detailsOffset" | "detailsLimit")) {
        return Err(super::bad(C, format!("unknown parameter {key}")));
    }
    let read_bool = |name: &str, default: bool| -> Result<bool> {
        match p.get(name) {
            None => Ok(default),
            Some(Value::Bool(value)) => Ok(*value),
            _ => Err(super::bad(C, format!("{name} must be true or false"))),
        }
    };
    let read_count = |name: &str, default: usize| -> Result<usize> {
        match p.get(name) {
            None => Ok(default),
            Some(v) => v
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| *n <= 1_000_000)
                .ok_or_else(|| super::bad(C, format!("{name} must be an integer between 0 and 1000000"))),
        }
    };
    let path = match p.get("path") {
        None => crate::teststrip_import::default_path().ok_or_else(|| super::bad(C, "path is required outside macOS"))?,
        Some(Value::String(path)) => PathBuf::from(path),
        _ => return Err(super::bad(C, "path must be a whole file path")),
    };
    if !path.is_absolute() {
        return Err(super::bad(C, "path must be absolute"));
    }
    crate::teststrip_import::run(
        s,
        &path,
        read_bool("preview", true)?,
        read_bool("updateExisting", false)?,
        read_count("detailsOffset", 0)?,
        read_count("detailsLimit", 200)?,
    )
}
#[cfg(target_arch = "wasm32")]
fn run(_: &mut Session, _: &Value) -> Result<Value> {
    Err(super::bad(C, "old Teststrip catalog import requires the desktop app"))
}
pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        query "library.importTeststrip",
        "Import Older Teststrip Catalog",
        [],
        None,
        "{path?: absolute SQLite catalog (macOS default if omitted), preview?: true, updateExisting?: false, detailsOffset?: 0, detailsLimit?: 200}; preview is read-only, explicit preview:false applies a single undoable batch. Original files and the old catalog are never written; previously made decisions retained unless updateExisting:true. Reports counts and paginated exact per-record changes.",
        super::always,
        run
    )]
}
