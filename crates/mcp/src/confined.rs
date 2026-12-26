//! Restricted automation with optional native catalog persistence. Hold directory capabilities and traverse every component
//! using no-follow opens relative to an already-open directory. Arbitrary engine commands,
//! remote windows, copying/moving, sidecars, and dynamic export locations
//! are not exposed here until their filesystem operations can use the same capabilities.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use lightcraft_engine::{
    EngineError, Session,
    catalog::{MemStore, Op, PhotoId, Source, Store, journal::SNAPSHOT},
    files, import,
    library::LibraryStores,
};
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
use serde_json::{Value, json};

use crate::{Backend, Headless, ToolResult, base64_encode, encode_image};

#[path = "confined_store.rs"]
mod persistent;
use persistent::ConfinedStore;

const MAX_FILE_BYTES: u64 = 512 << 20;
const MAX_BATCH: usize = 10_000;
const MAX_DEPTH: usize = lightcraft_engine::walk::MAX_DEPTH;

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

struct Root {
    requested: PathBuf,
    canonical: PathBuf,
    fd: OwnedFd,
}

impl Root {
    fn new(path: &str) -> Result<Self, String> {
        let requested = PathBuf::from(path);
        if !requested.is_absolute() {
            return Err("automation roots must be absolute existing directories".into());
        }
        let canonical = std::fs::canonicalize(&requested).map_err(error)?;
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        let mut fd = fs::open("/", flags, Mode::empty()).map_err(error)?;
        for component in canonical.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(part) => fd = fs::openat(&fd, part, flags, Mode::empty()).map_err(error)?,
                _ => return Err("canonical root is not an absolute directory".into()),
            }
        }
        Ok(Self { requested, canonical, fd })
    }

    fn components(&self, input: &str) -> Result<Vec<OsString>, String> {
        let path = Path::new(input);
        if input.is_empty() {
            return Err("empty automation path".into());
        }
        let rel = if path.is_absolute() {
            path.strip_prefix(&self.requested).or_else(|_| path.strip_prefix(&self.canonical)).map_err(|_| "path is outside the automation root")?
        } else {
            path
        };
        rel.components()
            .map(|c| match c {
                Component::Normal(p) => Ok(p.to_owned()),
                _ => Err("only ordinary path components inside the automation root are allowed".into()),
            })
            .collect()
    }

    fn directory(&self, components: &[OsString]) -> Result<OwnedFd, String> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut fd = fs::openat(&self.fd, ".", flags, Mode::empty()).map_err(error)?;
        for part in components {
            fd = fs::openat(&fd, part.as_os_str(), flags, Mode::empty()).map_err(error)?;
        }
        Ok(fd)
    }

    fn path(&self, components: &[OsString]) -> Result<String, String> {
        let mut path = self.canonical.clone();
        path.extend(components);
        path.into_os_string().into_string().map_err(|_| "non-UTF-8 automation path".into())
    }

    fn open_file(&self, components: &[OsString]) -> Result<std::fs::File, String> {
        let (name, parent) = components.split_last().ok_or("an individual file is required")?;
        let dir = self.directory(parent)?;
        let info = fs::statat(&dir, name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW).map_err(error)?;
        if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile || info.st_nlink != 1 {
            return Err("not a single-link regular automation file (symbolic links, hard links and special files are refused)".into());
        }
        let fd = fs::openat(&dir, name.as_os_str(), OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK, Mode::empty())
            .map_err(error)?;
        let file = std::fs::File::from(fd);
        let info = file.metadata().map_err(error)?;
        if !info.is_file() || info.nlink() != 1 {
            return Err("not a single-link regular automation file".into());
        }
        Ok(file)
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        let parts = self.components(path)?;
        let file = self.open_file(&parts)?;
        if file.metadata().map_err(error)?.len() > MAX_FILE_BYTES {
            return Err("automation file exceeds 512 MiB".into());
        }
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(error)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err("automation file exceeds 512 MiB".into());
        }
        Ok(bytes)
    }

    fn files(&self, input: &str, budget: &mut usize) -> Result<Vec<String>, String> {
        let components = self.components(input)?;
        let mut result = Vec::new();
        self.walk(&components, 0, budget, &mut result).map_err(|e| format!("{input}: {e}"))?;
        Ok(result)
    }

    fn walk(&self, parts: &[OsString], depth: usize, budget: &mut usize, result: &mut Vec<String>) -> Result<(), String> {
        if depth >= MAX_DEPTH || *budget == 0 {
            return Err("automation folder scan reached its limit".into());
        }
        *budget -= 1;
        // Classify the entry without following links before opening it. In particular,
        // an unreadable directory must report its failed directory open, not silently
        // fall through to a regular-file check and lose the actual permission error.
        let is_dir = if let Some((name, parent)) = parts.split_last() {
            let parent = self.directory(parent)?;
            let info = fs::statat(&parent, name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW).map_err(error)?;
            FileType::from_raw_mode(info.st_mode) == FileType::Directory
        } else {
            true
        };
        if is_dir {
            let dir = self.directory(parts)?;
            let mut names = Vec::new();
            let mut entries = Dir::read_from(&dir).map_err(error)?;
            while let Some(entry) = entries.read() {
                let entry = entry.map_err(error)?;
                let bytes = entry.file_name().to_bytes();
                if bytes.starts_with(b".") {
                    continue;
                }
                if names.len() >= MAX_BATCH {
                    return Err("automation directory contains too many entries".into());
                }
                names.push(OsStr::from_bytes(bytes).to_owned());
            }
            names.sort();
            for name in names {
                let mut next = parts.to_vec();
                next.push(name);
                self.walk(&next, depth + 1, budget, result)?;
            }
            return Ok(());
        }
        // Refuse symlinks (even a symlink to an allowed directory) and special files rather than
        // passing their paths to the engine or following them in a subsequent operation.
        let file = self.open_file(parts)?;
        drop(file);
        let path = self.path(parts)?;
        if import::is_supported(Path::new(&path)) {
            result.push(path);
        }
        Ok(())
    }

    fn write_new(&self, path: &str, bytes: &[u8]) -> Result<String, String> {
        let parts = self.components(path)?;
        let (name, parent) = parts.split_last().ok_or("an output file is required")?;
        let dir = self.directory(parent)?;
        // The final component must be new: no symlink, no hard-link overwrite, no replacing a
        // photo or settings file. The already-open parent cannot be redirected by swapping a link.
        let fd = fs::openat(
            &dir,
            name.as_os_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(error)?;
        let mut file = std::fs::File::from(fd);
        file.write_all(bytes).and_then(|_| file.sync_all()).map_err(|e| format!("output write failed (a partial file may remain): {e}"))?;
        self.path(&parts)
    }
}

const COMMANDS: &[&str] = &[
    "library.info",
    "library.state",
    "library.select",
    "catalog.query",
    "photo.inspect",
    "develop.controls",
    "develop.get",
    "develop.set",
    "crop.set",
    "crop.reset",
    "photo.rate",
    "photo.flag",
    "photo.label",
    "library.import",
    "app.export",
];

/// A capability-limited backend with optional native catalog persistence.
pub struct Confined {
    read: Arc<Root>,
    write: Root,
    inner: Headless,
    persistent: bool,
}

impl Confined {
    pub fn new(read: &str, write: &str, demo: bool) -> Result<Self, String> {
        let read = Arc::new(Root::new(read)?);
        let write = Root::new(write)?;
        // The native decoders and their render cache keys also consult process-global profile
        // folders. Never let inherited settings or model-specific files create an indirect read.
        lightcraft_engine::camera_profiles::disable_local_profiles();
        lightcraft_engine::lens_profiles::disable_local_profiles();
        let mut session = if demo { Session::with_demo() } else { Session::new() };
        let r = Arc::clone(&read);
        session.media.file_loader = Some(Arc::new(move |path, edge, with| files::load_vec(r.read(path)?, edge, with)));
        let r = Arc::clone(&read);
        session.media.file_probe = Some(Arc::new(move |path| files::probe_bytes(path, &r.read(path)?)));
        let r = Arc::clone(&read);
        session.media.file_bytes = Some(Arc::new(move |path| r.read(path)));
        let r = Arc::clone(&read);
        session.media.availability.set_probe(Arc::new(move |path| r.components(path).and_then(|parts| r.open_file(&parts)).is_ok()));
        session.media.online_only = |_| false;
        session.xmp.auto_write = false;
        Ok(Self { read, write, inner: Headless::new(session), persistent: false })
    }

    /// A catalog must be explicitly selected within both roots. Validate every original
    /// before adoption and enable journal writes only after all checks pass.
    pub fn open_library(&mut self, path: &str, demo: bool) -> Result<(), String> {
        if self.persistent {
            return Err("a confined library is already open".into());
        }
        let mut gate = ConfinedStore::open(&self.read, &self.write, path)?;
        let stores =
            LibraryStores { dir: gate.path().to_path_buf(), catalog: Box::new(gate.clone()), files: Box::new(MemStore::new()), on_disk: false };
        let read = Arc::clone(&self.read);
        self.inner
            .session
            .open_library_in_checked(stores, demo, move |catalog, report| {
                let deny = |message: String| EngineError::Other(message);
                if report.created == gate.existing()
                    || report.failed != 0
                    || report.torn_bytes != 0
                    || report.torn_fragments != 0
                    || report.damaged.is_some()
                    || report.upgraded_from.is_some()
                    || !report.repaired.is_empty()
                    || !report.kept.is_empty()
                    || !report.lost.is_empty()
                {
                    return Err(deny("confined mode refuses catalog migration or repair; use the ordinary app first".into()));
                }
                for photo in catalog.photos() {
                    if let Source::File { path } = &photo.source {
                        if !Path::new(path).is_absolute() {
                            return Err(deny(format!("catalog photo {} has a nonabsolute source", photo.id.0)));
                        }
                        read.components(path)
                            .and_then(|parts| read.open_file(&parts))
                            .map_err(|e| deny(format!("catalog photo {} source is not confined: {e}", photo.id.0)))?;
                    }
                }
                if gate.len(SNAPSHOT).map_err(|e| deny(e.to_string()))?.is_none() {
                    return Err(deny("initial confined catalog snapshot was not saved".into()));
                }
                gate.allow_writes();
                Ok(())
            })
            .map_err(error)?;
        self.inner.session.xmp.auto_write = false;
        self.persistent = true;
        self.inner.session.persist().map_err(error)?;
        Ok(())
    }

    /// Import only reviewed source bytes, not adjacent sidecars or transfers.
    /// An import refuses the whole requested path set if any cannot be confined.
    pub fn import_files(&mut self, params: &Value) -> Result<Value, String> {
        let fields = params.as_object().ok_or("import parameters must be an object")?;
        if fields.keys().any(|k| !matches!(k.as_str(), "paths" | "mode"))
            || params["mode"].as_str().is_some_and(|v| v != "add")
            || (!params["mode"].is_null() && !params["mode"].is_string())
        {
            return Err("confined import supports only paths and mode:add; no copy, move, sidecars, or other options".into());
        }
        let paths = params["paths"].as_array().filter(|a| !a.is_empty() && a.len() <= MAX_BATCH).ok_or("import needs 1 to 10000 paths")?;
        let mut files = Vec::new();
        let mut budget = MAX_BATCH;
        for path in paths {
            files.extend(self.read.files(path.as_str().ok_or("each import path must be a string")?, &mut budget)?);
            if files.len() > MAX_BATCH {
                return Err("too many automation files".into());
            }
        }
        files.sort();
        files.dedup();
        let mut photos = Vec::new();
        let mut rejected = Vec::new();
        let now = import::system_clock();
        // Bound duplicate discovery to a set of this call's candidates, not a catalog
        // scan once per file (10,000 paths against a million-photo catalog).
        let mut fresh: HashSet<&str> = files.iter().map(String::as_str).collect();
        for photo in self.inner.session.catalog.photos() {
            if fresh.is_empty() {
                break;
            }
            if let Source::File { path } = &photo.source {
                fresh.remove(path.as_str());
            }
        }
        for path in &files {
            if !fresh.contains(path.as_str()) {
                continue;
            }
            let bytes = self.read.read(path)?;
            let info = match files::probe_bytes(path, &bytes) {
                Ok(info) => info,
                Err(why) => {
                    rejected.push(json!({"path": path, "reason": why}));
                    continue;
                }
            };
            let id = self.inner.session.catalog.alloc_photo_id();
            let photo = import::photo_in_place(&self.inner.session, id, path.clone(), info, None, &Default::default(), &now);
            photos.push((id, Op::AddPhoto { photo: Box::new(photo) }));
        }
        if photos.is_empty() && !rejected.is_empty() {
            return Err(format!("no readable photos in confined import: {}", json!(rejected)));
        }
        let ids: Vec<_> = photos.iter().map(|(id, _)| id.0).collect();
        if !photos.is_empty() {
            self.inner.session.commit("Confined import", Op::Batch { ops: photos.into_iter().map(|(_, op)| op).collect() }).map_err(error)?;
            self.inner.session.execute("library.select", &json!({"ids": ids, "active": ids[0]})).map_err(error)?;
            self.inner.session.persist().map_err(error)?;
        }
        Ok(json!({"imported": ids, "files": files.len(), "rejected": rejected, "sidecars": "not read in confined mode"}))
    }

    fn picture(&mut self, params: &Value) -> Result<(Vec<u8>, Value), String> {
        let fields = params.as_object().ok_or("render parameters must be an object")?;
        if fields.keys().any(|k| !matches!(k.as_str(), "id" | "size" | "max_side" | "longEdge" | "format" | "path" | "quality")) {
            return Err("confined render/export accepts only id, size/longEdge, format png/jpeg, quality and an optional exact path".into());
        }
        let id = if let Some(id) = params.get("id").filter(|v| !v.is_null()) {
            id.as_u64().map(PhotoId).ok_or("invalid photo id")?
        } else {
            self.inner.session.active().ok_or("no active photo")?
        };
        let size =
            params.get("size").or(params.get("max_side")).or(params.get("longEdge")).and_then(Value::as_u64).unwrap_or(1024).clamp(16, 4096) as usize;
        let path = params.get("path").and_then(Value::as_str);
        if params.get("path").is_some_and(|v| !v.is_null() && !v.is_string()) {
            return Err("path must be a string".into());
        }
        let format = params.get("format").and_then(Value::as_str).or_else(|| path.and_then(|p| Path::new(p).extension()?.to_str())).unwrap_or("png");
        if !matches!(format, "png" | "jpeg" | "jpg") {
            return Err("confined render supports PNG or JPEG".into());
        }
        let mime = if format == "png" { "image/png" } else { "image/jpeg" };
        if let Some(path) = path {
            let ext = Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("");
            if (format == "png" && ext != "png") || (format != "png" && !matches!(ext, "jpeg" | "jpg")) {
                return Err("output extension does not match the render format".into());
            }
            self.write.components(path)?;
        }
        let img = self.inner.session.render_now(id, size, size)?.image;
        let quality = params.get("quality").and_then(Value::as_u64).unwrap_or(92).clamp(1, 100) as u8;
        let bytes = encode_image(format, &img, quality)?;
        let mut meta = json!({"id": id.0, "width": img.width, "height": img.height, "mime": mime});
        if let Some(path) = path {
            meta["path"] = json!(self.write.write_new(path, &bytes)?);
        }
        Ok((bytes, meta))
    }

    fn export(&mut self, params: &Value) -> Result<Value, String> {
        if params["path"].as_str().is_none() {
            return Err("confined export requires an exact new file path inside the write root".into());
        }
        let (_, meta) = self.picture(params)?;
        Ok(meta)
    }
}

impl Backend for Confined {
    fn describe(&self) -> String {
        if self.persistent { "confined persistent catalog" } else { "confined in-memory" }.into()
    }
    fn has_ui(&self) -> bool {
        false
    }
    fn runs_exports_here(&self) -> bool {
        false
    }
    fn agent_folders(&self) -> Value {
        json!({"read_folder": self.read.canonical, "write_folder": self.write.canonical, "confined": true,
            "persistent": self.persistent,
            "note": "Automation using pinned roots. Only validated current-format catalogs are supported. Live windows, ingest and arbitrary filesystem commands are unavailable."})
    }
    fn allows_tool(&self, name: &str) -> bool {
        if let Some(id) = name.strip_prefix("cmd_") {
            return COMMANDS.contains(&id.replace('_', ".").as_str());
        }
        matches!(
            name,
            "agent_folders"
                | "command_list"
                | "command_run"
                | "command_batch"
                | "query_photos"
                | "select_photos"
                | "list_controls"
                | "get_develop"
                | "set_develop"
                | "crop"
                | "import"
                | "render_photo"
                | "render_preview"
                | "export"
        )
    }
    fn describe_tool(&self, tool: &mut Value) {
        let Some(name) = tool["name"].as_str() else { return };
        let (description, keys): (&str, &[&str]) = match name {
            "agent_folders" => ("The enforced read and write roots selected when this MCP session started.", &[]),
            "import" | "cmd_library_import" => {
                ("Add-in-place to this session from the read root. No sidecars or copying/moving.", &["paths", "mode"])
            }
            "render_photo" | "render_preview" => (
                "Render one photo as PNG/JPEG, at most 4096 pixels. An optional save path must be a new file within the write root.",
                &["id", "size", "max_side", "format", "path", "quality"],
            ),
            "export" | "cmd_app_export" => (
                "Render one photo into a new exact PNG/JPEG file in the write root. No overwrite or dynamic output paths.",
                &["id", "path", "format", "longEdge", "quality"],
            ),
            "set_develop" => ("Set numerical develop controls only.", &["id", "values"]),
            "command_run" | "command_batch" => {
                tool["description"] = json!("Only commands listed for this constrained backend are accepted; each step is checked.");
                return;
            }
            _ => return,
        };
        tool["description"] = json!(description);
        if let Some(properties) = tool["inputSchema"]["properties"].as_object_mut() {
            properties.retain(|k, _| keys.contains(&k.as_str()));
        }
        if let Some(required) = tool["inputSchema"]["required"].as_array_mut() {
            required.retain(|key| key.as_str().is_some_and(|key| keys.contains(&key)));
        }
    }
    fn constrained_tool(&mut self, name: &str, args: &Value) -> Option<ToolResult> {
        match name {
            "import" => Some(match self.import_files(args) {
                Ok(v) => ToolResult::json(v),
                Err(e) => ToolResult::error(e),
            }),
            "export" => Some(match self.export(args) {
                Ok(v) => ToolResult::json(v),
                Err(e) => ToolResult::error(e),
            }),
            "set_develop" if args.get("settings").is_some() => Some(ToolResult::error("only scalar develop controls are supported")),
            "render_preview" | "render_photo" => Some(match self.picture(args) {
                Ok((bytes, meta)) => ToolResult {
                    content: vec![
                        json!({"type":"image","data": base64_encode(&bytes), "mimeType": meta["mime"]}),
                        json!({"type":"text","text":meta.to_string()}),
                    ],
                    is_error: false,
                    structured: Some(meta),
                },
                Err(e) => ToolResult::error(e),
            }),
            _ => None,
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        match method {
            "engine.commands" => {
                // Filter specs before consulting enabled callbacks: unreviewed commands must not
                // run even their availability logic (some callbacks inspect external resources).
                let mut list: Vec<Value> = lightcraft_engine::cmd::command_specs()
                    .iter()
                    .filter(|c| COMMANDS.contains(&c.id))
                    .map(|c| serde_json::to_value(c.info(&self.inner.session)).unwrap_or_default())
                    .collect();
                for command in &mut list {
                    if command["id"] == "library.import" {
                        command["params"] = json!("{paths: [path], mode?: add} — only allowed read-root paths, add in place, no adjacent XMP");
                    }
                }
                list.push(json!({"id":"app.export","label":"Export New File","menu":[],"shortcut":null,
                    "params":"{path: exact new PNG or JPEG file under write root, id?, format?: png|jpeg, longEdge?: number, quality?: number}",
                    "enabled": self.inner.session.active().is_some(), "read_only":false}));
                Ok(Value::Array(list))
            }
            "engine.execute" => {
                let id = params["command"].as_str().ok_or("missing command")?;
                if !COMMANDS.contains(&id) {
                    return Err(format!("command {id} is unavailable in confined automation"));
                }
                let p = params.get("params").cloned().unwrap_or_else(|| json!({}));
                match id {
                    "library.import" => self.import_files(&p),
                    "app.export" => self.export(&p),
                    "develop.set" if p.get("settings").is_some() => Err("only scalar develop controls are supported".into()),
                    _ => {
                        let result = self.inner.call(method, params)?;
                        if self.persistent {
                            self.inner.session.persist().map_err(error)?;
                        }
                        Ok(result)
                    }
                }
            }
            _ => Err(format!("method {method} is unavailable in confined automation")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::call_tool;

    #[test]
    fn quarantine_commands_are_denied_even_with_explicit_confirm() {
        let root = fixture();
        let mut backend = Confined::new(root.join("read").to_str().unwrap(), root.join("write").to_str().unwrap(), false).unwrap();
        let commands = backend.call("engine.commands", json!({})).unwrap();
        for command in ["archive.prepareCleanup", "archive.cleanup", "archive.putBack", "archive.receipts"] {
            assert!(commands.as_array().unwrap().iter().all(|c| c["id"] != command));
            assert!(!backend.allows_tool(&format!("cmd_{}", command.replace('.', "_"))));
            let denied = backend
                .call("engine.execute", json!({"command":command,"params":{"plan":"1","receipt":"1","to":"quarantine","confirm":true}}))
                .unwrap_err();
            assert!(denied.contains("unavailable in confined automation"));
        }
        drop(backend);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn fixture() -> PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "teststrip-confinement-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("read/nested")).unwrap();
        std::fs::create_dir_all(root.join("write")).unwrap();
        root
    }

    #[test]
    fn capabilities_reject_escape_symlinks_and_replacement() {
        use std::os::unix::fs::symlink;
        let root = fixture();
        let read = Root::new(root.join("read").to_str().unwrap()).unwrap();
        let write = Root::new(root.join("write").to_str().unwrap()).unwrap();
        let outside = root.join("other");
        std::fs::write(&outside, b"outside").unwrap();
        std::fs::write(root.join("read/nested/ok.jpg"), b"inside").unwrap();
        assert_eq!(read.read("nested/ok.jpg").unwrap(), b"inside");
        assert!(read.read("../other").is_err());
        assert!(read.read(outside.to_str().unwrap()).is_err());
        symlink(&outside, root.join("read/link.jpg")).unwrap();
        std::fs::hard_link(&outside, root.join("read/hard.jpg")).unwrap();
        assert!(read.read("hard.jpg").is_err(), "a hard link aliases bytes outside the root");
        symlink(&root, root.join("read/nested/link")).unwrap();
        assert!(read.read("link.jpg").is_err());
        assert!(read.read("nested/link/other").is_err());
        let mut budget = MAX_BATCH;
        assert!(read.files("nested", &mut budget).is_err());
        symlink(&root, root.join("write/link")).unwrap();
        symlink(&outside, root.join("write/alias.jpg")).unwrap();
        assert!(write.write_new("link/other", b"overwrite").is_err());
        assert!(write.write_new("alias.jpg", b"overwrite").is_err());
        assert!(write.write_new("../other", b"overwrite").is_err());
        assert!(write.write_new("new.png", b"new").is_ok());
        assert!(write.write_new("new.png", b"replacement").is_err());
        assert_eq!(std::fs::read(outside).unwrap(), b"outside");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn flat_catalog_reopens_and_rejects_external_or_linked_sources() {
        use std::os::unix::fs::symlink;
        let root = fixture();
        let approved = root.join("read");
        let lib = approved.join("library");
        std::fs::create_dir(&lib).unwrap();
        let input = approved.join("nested/ok.png");
        let pixels = lightcraft_raster::Rgba8::from_fn(32, 32, |_, _| [100, 120, 140, 255]);
        let image = encode_image("png", &pixels, 92).unwrap();
        std::fs::write(&input, &image).unwrap();
        let outside = root.join("outside.png");
        std::fs::write(&outside, &image).unwrap();
        let path = approved.to_str().unwrap();
        let library = lib.to_str().unwrap();
        let mut b = Confined::new(path, path, false).unwrap();
        b.open_library(library, false).unwrap();
        let out = b.import_files(&json!({"paths": ["nested/ok.png"]})).unwrap();
        let id = out["imported"][0].as_u64().unwrap();
        b.call("engine.execute", json!({"command": "photo.rate", "params": {"ids":[id], "rating":4}})).unwrap();
        let mut other = Confined::new(path, path, false).unwrap();
        assert!(other.open_library(library, false).is_err(), "same catalog must stay locked");
        drop(b);
        other.open_library(library, false).unwrap();
        assert_eq!(other.inner.session.catalog.photo(PhotoId(id)).unwrap().rating, 4);
        assert_eq!(other.inner.session.catalog.len(), 1);
        drop(other);
        std::fs::remove_file(&input).unwrap();
        symlink(&outside, &input).unwrap();
        let mut b = Confined::new(path, path, false).unwrap();
        assert!(b.open_library(library, false).is_err(), "stored symlink path must fail before adoption");
        assert_eq!(b.inner.session.catalog.len(), 0);
        std::fs::remove_file(&input).unwrap();

        // A legitimate current-format catalog can refer to files outside approved roots. It
        // must be refused before exposing those photos or enabling journal writes.
        use lightcraft_engine::catalog::{
            Photo,
            journal::{Journal, LOG},
        };
        let mem = MemStore::new();
        let (mut journal, mut cat, _) = Journal::open(Box::new(mem.clone())).unwrap();
        let id = cat.alloc_photo_id();
        let photo = Photo::new(id, Source::File { path: outside.to_str().unwrap().to_owned() }, "outside.png", "PNG", 32, 32, "2026-12-25");
        cat.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        journal.snapshot(&cat).unwrap();
        let hostile = approved.join("hostile");
        std::fs::create_dir(&hostile).unwrap();
        std::fs::write(hostile.join(SNAPSHOT), mem.get(SNAPSHOT).unwrap()).unwrap();
        if let Some(log) = mem.get(LOG) {
            std::fs::write(hostile.join(LOG), log).unwrap();
        }
        assert!(b.open_library(hostile.to_str().unwrap(), false).is_err());
        assert_eq!(b.inner.session.catalog.len(), 0);
        // Also refuse the catalog itself if it is a link (or hard link) to a different file.
        let linked = approved.join("linked");
        std::fs::create_dir(&linked).unwrap();
        symlink(hostile.join(SNAPSHOT), linked.join(SNAPSHOT)).unwrap();
        assert!(b.open_library(linked.to_str().unwrap(), false).is_err());
        std::fs::remove_file(linked.join(SNAPSHOT)).unwrap();
        std::fs::hard_link(hostile.join(SNAPSHOT), linked.join(SNAPSHOT)).unwrap();
        assert!(b.open_library(linked.to_str().unwrap(), false).is_err());
        drop(b);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn segmented_catalog_crosses_inline_threshold_and_reopens_safely() {
        use lightcraft_engine::catalog::{
            Photo, SEGMENTS_FOLDER,
            journal::{Journal, SnapshotPolicy},
        };
        use std::os::unix::fs::symlink;
        let root = fixture();
        let approved = root.join("read");
        let lib = approved.join("segments-test");
        std::fs::create_dir(&lib).unwrap();
        let path = approved.to_str().unwrap();
        let library = lib.to_str().unwrap();
        let read = Root::new(path).unwrap();
        let write = Root::new(path).unwrap();
        let store = ConfinedStore::open(&read, &write, library).unwrap();
        let (mut journal, mut cat, _) = Journal::open(Box::new(store)).unwrap();
        let count = SnapshotPolicy::default().inline_settings + 1;
        for n in 0..count {
            let id = cat.alloc_photo_id();
            let mut photo = Photo::new(id, Source::Demo { scene: n as u32 % 4 }, "demo", "PNG", 32, 32, "2026-12-25");
            if n == 0 {
                photo.meta.keywords = vec!["one\ntwo".into()];
            }
            cat.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        }
        journal.snapshot(&cat).unwrap();
        drop(journal);
        let snapshot: Value = serde_json::from_slice(&std::fs::read(lib.join(SNAPSHOT)).unwrap()).unwrap();
        assert!(snapshot["files"].is_array(), "real native segment threshold should produce a manifest");
        let folder = lib.join(SEGMENTS_FOLDER);
        assert!(folder.is_dir());
        let mut b = Confined::new(path, path, false).unwrap();
        b.open_library(library, false).unwrap();
        assert_eq!(b.inner.session.catalog.len(), count);
        let original = b.inner.session.catalog.photo(PhotoId(1)).unwrap();
        assert_eq!(original.meta.keywords, ["one\ntwo"]); // no automatic catalog maintenance
        let id = b.inner.session.catalog.photos().next().unwrap().id;
        b.call("engine.execute", json!({"command":"photo.rate","params":{"ids":[id.0],"rating":5}})).unwrap();
        b.inner.session.close_library().unwrap();
        drop(b);
        let mut b = Confined::new(path, path, false).unwrap();
        b.open_library(library, false).unwrap();
        assert_eq!(b.inner.session.catalog.photo(id).unwrap().rating, 5);
        drop(b);

        // A symlink at a generated name (even one not currently referenced) is refused.
        let outside = root.join("other");
        std::fs::write(&outside, b"not a segment").unwrap();
        symlink(&outside, folder.join("point-999999.seg")).unwrap();
        let mut b = Confined::new(path, path, false).unwrap();
        assert!(b.open_library(library, false).is_err());
        std::fs::remove_file(folder.join("point-999999.seg")).unwrap();
        std::fs::hard_link(&outside, folder.join("point-999999.seg")).unwrap();
        assert!(b.open_library(library, false).is_err());
        std::fs::remove_file(folder.join("point-999999.seg")).unwrap();
        // Backup pins protect source segments following an interrupted archive operation.
        std::fs::write(folder.join("backup-pin-point-1.seg.hold"), b"fixture").unwrap();
        assert!(b.open_library(library, false).is_err());
        std::fs::remove_file(folder.join("backup-pin-point-1.seg.hold")).unwrap();
        // Simulate a partial immutable file left before manifest publication. Reopen uses
        // the previous complete manifest, not the unreferenced file.
        std::fs::write(folder.join("point-999999.seg"), b"partial").unwrap();
        b.open_library(library, false).unwrap();
        assert_eq!(b.inner.session.catalog.len(), count);
        drop(b);

        // A segmented manifest containing an outside reference is refused before adoption.
        let hostile = approved.join("hostile-segmented");
        std::fs::create_dir(&hostile).unwrap();
        let store = ConfinedStore::open(&read, &write, hostile.to_str().unwrap()).unwrap();
        let (mut journal, mut cat, _) = Journal::open(Box::new(store)).unwrap();
        for n in 0..count {
            let id = cat.alloc_photo_id();
            let source =
                if n == count - 1 { Source::File { path: outside.to_str().unwrap().to_owned() } } else { Source::Demo { scene: n as u32 % 4 } };
            let photo = Photo::new(id, source, "fixture", "PNG", 32, 32, "2026-12-25");
            cat.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        }
        journal.snapshot(&cat).unwrap();
        drop(journal);
        let mut b = Confined::new(path, path, false).unwrap();
        assert!(b.open_library(hostile.to_str().unwrap(), false).is_err());
        assert_eq!(b.inner.session.catalog.len(), 0);
        drop(b);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persistent_store_refuses_replaced_lease_and_archive_backup() {
        use lightcraft_engine::catalog::lock::LOCK;
        let root = fixture();
        let approved = root.join("read");
        let lib = approved.join("lease");
        std::fs::create_dir(&lib).unwrap();
        let path = approved.to_str().unwrap();
        let read = Root::new(path).unwrap();
        let write = Root::new(path).unwrap();
        let mut store = ConfinedStore::open(&read, &write, lib.to_str().unwrap()).unwrap();
        std::fs::rename(lib.join(LOCK), lib.join("displaced-lock")).unwrap();
        std::fs::write(lib.join(LOCK), b"replacement").unwrap();
        assert!(store.write_atomic(SNAPSHOT, b"must not publish").is_err());
        assert!(!lib.join(SNAPSHOT).exists());
        drop(store);

        let backup = approved.join("backup");
        std::fs::create_dir(&backup).unwrap();
        std::fs::write(backup.join("catalog.backup-owner"), b"owner").unwrap();
        assert!(ConfinedStore::open(&read, &write, backup.to_str().unwrap()).is_err());
        assert!(!backup.join(LOCK).exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn confined_decoder_ignores_external_global_profiles() {
        // Isolate the one-way process-wide decoder policy from the other tests.
        if let Some(root) = std::env::var_os("TESTSTRIP_CONFINED_PROFILE_FIXTURE") {
            let root = PathBuf::from(root);
            let cam = "Confined fixture camera";
            assert!(lightcraft_engine::camera_profiles::get(cam).is_some(), "external fixture is readable before confinement");
            assert!(lightcraft_engine::lens_profiles::database().is_some(), "external lens fixture is readable before confinement");
            let _backend = Confined::new(root.join("read").to_str().unwrap(), root.join("write").to_str().unwrap(), false).unwrap();
            assert!(lightcraft_engine::camera_profiles::dir().is_none());
            assert!(lightcraft_engine::camera_profiles::get(cam).is_none(), "cached external profile must not cross the boundary");
            assert!(lightcraft_engine::camera_profiles::get("Canon EOS D60").is_some(), "bundled profiles still work");
            assert!(lightcraft_engine::lens_profiles::dir().is_none());
            assert!(lightcraft_engine::lens_profiles::database().is_none());
            let _ = lightcraft_engine::camera_profiles::cache_key(); // native render path: must use bundled-only key
            return;
        }
        let root = fixture();
        let cameras = root.join("external-camera-profiles");
        let lenses = root.join("external-lens-profiles");
        std::fs::create_dir_all(&cameras).unwrap();
        std::fs::create_dir_all(&lenses).unwrap();
        let (_, bundled) = lightcraft_engine::camera_profiles::BUNDLED[0];
        let cam = "Confined fixture camera";
        std::fs::write(cameras.join(lightcraft_engine::camera_profiles::file_name(cam)), bundled.replace("Canon EOS D60", cam)).unwrap();
        std::fs::write(
            lenses.join("fixture.xml"),
            r#"<lensdatabase>
          <camera><maker>Testcam</maker><model>TC-1</model><mount>T</mount><cropfactor>1.5</cropfactor></camera>
          <lens><maker>Testcam</maker><model>Testcam 18-55mm f/3.5-5.6</model><mount>T</mount><cropfactor>1.5</cropfactor>
          <calibration><distortion model="poly3" focal="18" k1="-0.03" /></calibration></lens></lensdatabase>"#,
        )
        .unwrap();
        let _serial = crate::serial_sockets_and_children();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "confined::tests::confined_decoder_ignores_external_global_profiles", "--nocapture"])
            .env("TESTSTRIP_CONFINED_PROFILE_FIXTURE", &root)
            .env("LIGHTCRAFT_CAMERA_PROFILES", &cameras)
            .env("LIGHTCRAFT_LENSFUN_DIR", &lenses)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"), "child test did not run");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn real_tool_calls_import_nested_files_and_refuse_indirect_escape() {
        use std::os::unix::fs::symlink;
        let root = fixture();
        let read = root.join("read");
        let write = root.join("write");
        let input = read.join("nested/ok.png");
        let outside = root.join("outside.png");
        let pixels = lightcraft_raster::Rgba8::from_fn(32, 32, |_, _| [100, 120, 140, 255]);
        std::fs::write(&input, encode_image("png", &pixels, 92).unwrap()).unwrap();
        std::fs::write(&outside, b"outside").unwrap();
        let mut b = Confined::new(read.to_str().unwrap(), write.to_str().unwrap(), false).unwrap();
        let imported = call_tool(&mut b, "import", &json!({"paths":["nested"]}));
        assert!(!imported.is_error, "{imported:?}");
        assert_eq!(b.inner.session.catalog.len(), 1);
        let preview = call_tool(&mut b, "render_photo", &json!({"path":"new.png"}));
        assert!(!preview.is_error, "{preview:?}");
        assert!(write.join("new.png").exists());
        assert!(call_tool(&mut b, "render_photo", &json!({"path":"../outside.png"})).is_error);
        assert!(call_tool(&mut b, "command_run", &json!({"id":"library.import","params":{"paths":[outside],"mode":"copy"}})).is_error);
        assert!(call_tool(&mut b, "command_batch", &json!({"steps":[{"id":"ingest.start","params":{"paths":[outside]}},{"id":"library.open","params":{"path":outside}}], "stop_on_error":false})).is_error);
        assert!(call_tool(&mut b, "command_run", &json!({"id":"app.export","params":{"path":"safe.png","watermark":{"image":outside}}})).is_error);
        // A catalog record was valid at import; replacing the source by a symlink must not
        // turn subsequent reads into reads of that outside file.
        std::fs::remove_file(&input).unwrap();
        symlink(&outside, &input).unwrap();
        let source = b.inner.session.catalog.photos().next().unwrap();
        let Source::File { path } = &source.source else { panic!("not a file") };
        assert!(b.inner.session.media.file_bytes.as_ref().unwrap()(path).is_err());
        assert_eq!(std::fs::read(outside).unwrap(), b"outside");
        std::fs::remove_dir_all(root).unwrap();
    }
}
