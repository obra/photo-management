//! Adding an archive in place: `ingest.start` and what goes with it. The work itself is `crate::ingest`.

use super::{CommandSpec, cmd};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::time::Duration;

    use serde_json::{Value, json};

    use crate::cmd::bad;
    use crate::ingest::{self, Format, Request};
    use crate::{Result, Session};

    fn strings(p: &Value, key: &str, command: &str) -> Result<Vec<String>> {
        match p.get(key) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::String(one)) => Ok(vec![one.clone()]),
            Some(Value::Array(all)) => {
                let texts = all.iter().map(|v| v.as_str().map(str::to_owned));
                texts.collect::<Option<Vec<_>>>().ok_or_else(|| bad(command, format!("`{key}` must be a list of texts")))
            }
            Some(_) => Err(bad(command, format!("`{key}` must be a list of texts"))),
        }
    }

    fn number(p: &Value, command: &str) -> Result<Option<u32>> {
        match p.get("id") {
            None | Some(Value::Null) => Ok(None),
            Some(v) => {
                let id = v.as_u64().and_then(|n| u32::try_from(n).ok());
                id.map(Some).ok_or_else(|| bad(command, "`id` must be an import's number (`ingest.sessions` lists them)"))
            }
        }
    }

    fn need(p: &Value, command: &str) -> Result<u32> {
        number(p, command)?.ok_or_else(|| bad(command, "`id` is needed (`ingest.sessions` lists the imports)"))
    }

    /// The answer once an import was set going: how it stands, after all of it with `wait`.
    fn going(s: &mut Session, p: &Value, id: u32) -> Value {
        if p.get("wait").and_then(Value::as_bool) == Some(true) {
            ingest::finish(s);
        }
        let mut out = ingest::state(s);
        out["id"] = json!(id);
        out
    }

    pub fn start(s: &mut Session, p: &Value) -> Result<Value> {
        const C: &str = "ingest.start";
        let paths: Vec<String> = strings(p, "paths", C)?.into_iter().filter(|p| !p.trim().is_empty()).collect();
        if paths.is_empty() {
            return Err(bad(C, "no folders to add"));
        }
        if let Some(relative) = paths.iter().find(|p| !std::path::Path::new(p).is_absolute()) {
            return Err(bad(C, format!("`{relative}` is not a whole path")));
        }
        let keywords = strings(p, "keywords", C)?;
        for k in &keywords {
            s.catalog.check_keyword_name(k).map_err(|e| bad(C, e.to_string()))?;
        }
        let album = match p.get("album") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let regular = v.as_u64().filter(|id| s.catalog.album(lightcraft_catalog::AlbumId(*id)).is_some_and(|a| !a.is_smart()));
                Some(regular.ok_or_else(|| bad(C, "album must be a regular album"))?)
            }
        };
        if p.get("wait").and_then(Value::as_bool) == Some(true) && ingest::is_paused(s) {
            return Err(bad(C, "resume or cancel the paused import before waiting for another"));
        }
        let request = Request { paths, exclude: strings(p, "exclude", C)?, keywords, album };
        let id = ingest::start(s, request)?;
        Ok(going(s, p, id))
    }

    pub fn state(s: &mut Session, _: &Value) -> Result<Value> {
        Ok(ingest::state(s))
    }

    pub fn pump(s: &mut Session, p: &Value) -> Result<Value> {
        let budget = p.get("budgetMs").and_then(Value::as_u64).unwrap_or(10);
        Ok(json!({"active": ingest::pump(s, Some(Duration::from_millis(budget)))}))
    }

    pub fn pause(s: &mut Session, _: &Value) -> Result<Value> {
        Ok(json!({"paused": ingest::pause(s)}))
    }

    pub fn resume(s: &mut Session, p: &Value) -> Result<Value> {
        let requested = number(p, "ingest.resume")?;
        if p.get("wait").and_then(Value::as_bool) == Some(true)
            && ingest::is_paused(s)
            && requested.is_some_and(|id| ingest::state(s)["id"].as_u64() != Some(u64::from(id)))
        {
            return Err(bad("ingest.resume", "resume or cancel the paused import before waiting for another"));
        }
        let id = ingest::resume(s, requested)?;
        Ok(going(s, p, id))
    }

    pub fn cancel(s: &mut Session, _: &Value) -> Result<Value> {
        Ok(json!({"cancelled": ingest::cancel(s)}))
    }

    pub fn sessions(s: &mut Session, _: &Value) -> Result<Value> {
        Ok(json!({"sessions": ingest::sessions(s)}))
    }

    pub fn report(s: &mut Session, p: &Value) -> Result<Value> {
        const C: &str = "ingest.report";
        let format = match p.get("format").and_then(Value::as_str) {
            None => Format::default(),
            Some(name) => Format::parse(name).ok_or_else(|| bad(C, format!("unknown format `{name}` (json|text|csv)")))?,
        };
        ingest::report(s, need(p, C)?, format)
    }

    pub fn retry(s: &mut Session, p: &Value) -> Result<Value> {
        let id = need(p, "ingest.retry")?;
        let again = ingest::retry(s, id)?;
        let mut out = going(s, p, id);
        out["again"] = json!(again);
        Ok(out)
    }
}

/// In the browser there are no folders to add photos from where they are.
#[cfg(target_arch = "wasm32")]
mod native {
    use serde_json::{Value, json};

    use crate::cmd::bad;
    use crate::{Result, Session};

    fn refuse(command: &str) -> Result<Value> {
        Err(bad(command, "adding photos where they are needs the desktop app"))
    }
    pub fn start(_: &mut Session, _: &Value) -> Result<Value> {
        refuse("ingest.start")
    }
    pub fn state(_: &mut Session, _: &Value) -> Result<Value> {
        Ok(json!({"active": false, "next": []}))
    }
    pub fn pump(_: &mut Session, _: &Value) -> Result<Value> {
        Ok(json!({"active": false}))
    }
    pub fn pause(_: &mut Session, _: &Value) -> Result<Value> {
        Ok(json!({"paused": false}))
    }
    pub fn resume(_: &mut Session, _: &Value) -> Result<Value> {
        refuse("ingest.resume")
    }
    pub fn cancel(_: &mut Session, _: &Value) -> Result<Value> {
        Ok(json!({"cancelled": null}))
    }
    pub fn sessions(_: &mut Session, _: &Value) -> Result<Value> {
        Ok(json!({"sessions": []}))
    }
    pub fn report(_: &mut Session, _: &Value) -> Result<Value> {
        refuse("ingest.report")
    }
    pub fn retry(_: &mut Session, _: &Value) -> Result<Value> {
        refuse("ingest.retry")
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "ingest.start",
            "Add Folders in Place",
            [],
            None,
            "{paths: [string], exclude?: [string], keywords?: [string], album?: id, wait?: false} → {id, active, status, found, added, here, copies, changed, refused, waiting, videos, sidecars, hidden, other, leftOut, folders, unreadableFolders, walking, perSecond, secondsLeft?, drives, stuckFolders, next} — add every photo in these folders (whole paths) and below them to the library where it is: nothing is copied or moved, and only the start of each file is read. For a whole archive: no limit on the number of files, a queue for each drive, a record beside the library of what became of each file. The folders NAS systems and other photo applications keep for themselves are left out, and `exclude` adds names (`Exports`, `*.tmp`) or whole paths. A file with the same bytes as a photo of the library is not added again; the report names it. Begins when the import under way is done. `wait: true` returns when all is read (scripts)",
            super::always,
            native::start
        ),
        cmd!(
            query "ingest.state",
            "Adding Folders: State",
            [],
            None,
            "{} → {active, id?, status?: running | paused, found?, added?, here?, refused?, waiting?, walking?, perSecond?, secondsLeft?, drives?: [{name, kind, width, waiting, reading, answers, stuck: [{path, seconds}]}], last?, next: [id]} — how the import under way stands; `found` = `added` + `here` + `refused` + `waiting` at any moment. `last` is the one that ended last",
            super::always,
            native::state
        ),
        cmd!(
            query "ingest.pump",
            "Add Folders in the Background",
            [],
            None,
            "{budgetMs?: 10} → {active} — cheap to call every frame (the app does): takes in what the readers have read and adds it to the library",
            super::always,
            native::pump
        ),
        cmd!(
            "ingest.pause",
            "Pause Adding Folders",
            [],
            None,
            "{} → {paused} — read no more files until `ingest.resume`; what was read is added",
            super::always,
            native::pause
        ),
        cmd!(
            "ingest.resume",
            "Resume Adding Folders",
            [],
            None,
            "{id?, wait?: false} → as ingest.start — go on with the import that is paused, or with one that was interrupted or cancelled (the latest without `id`), where it stopped",
            super::always,
            native::resume
        ),
        cmd!(
            "ingest.cancel",
            "Stop Adding Folders",
            [],
            None,
            "{} → {cancelled: id | null} — end the import under way; what it added stays (Undo takes it back)",
            super::always,
            native::cancel
        ),
        cmd!(
            query "ingest.sessions",
            "Folders Added",
            [],
            None,
            "{} → {sessions: [{id, status: waiting | running | paused | finished | interrupted | cancelled | undone, why?, started, ended, paths, canResume, found, added, here, copies, changed, refused, videos, sidecars, hidden, other, leftOut, folders, unreadableFolders}]} — every import of this library, the latest first",
            super::always,
            native::sessions
        ),
        cmd!(
            query "ingest.report",
            "Report of Folders Added",
            [],
            None,
            "{id, format?: json | text | csv} → {id, status, found, added, here, refused, refusedFiles: [{path, why, text, detail}], copyFiles: [{path, of}], changedFiles, leftOutFolders, unreadable: [{path, why}]}, or {id, text} for text and csv — what became of every file of an import",
            super::always,
            native::report
        ),
        cmd!(
            "ingest.retry",
            "Try Refused Files Again",
            [],
            None,
            "{id, wait?: false} → as ingest.start, and {again} — read the files that import refused, and the folders it could not list, once more",
            super::always,
            native::retry
        ),
    ]
}
