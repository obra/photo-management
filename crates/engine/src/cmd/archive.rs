//! Native catalog backup and point-in-time recovery commands.
use std::path::Path;

use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd, has_library};
use crate::{Result, Session};

fn native(s: &Session) -> std::result::Result<(), String> {
    if s.library.as_ref().is_some_and(|l| l.on_disk) { Ok(()) } else { Err("a native library must be open".into()) }
}

fn string<'a>(params: &'a Value, key: &str, command: &str) -> Result<&'a str> {
    params.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| bad(command, format!("{key} is required")))
}

fn optional<'a>(params: &'a Value, key: &str, command: &str) -> Result<Option<&'a str>> {
    if params.get(key).is_none_or(Value::is_null) { Ok(None) } else { string(params, key, command).map(Some) }
}

fn confirm(params: &Value, command: &str) -> Result<()> {
    if params.get("confirm").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(bad(command, "confirm:true is required for catalog recovery"))
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(read "archive.volumes", "Archive Volumes", [], None, "{inspect?: false, candidateRoots?: [absolute folder paths]} → {volumes}", native, |s,p| {
            let inspect = p.get("inspect").and_then(Value::as_bool).unwrap_or(false);
            let mut candidates = Vec::new();
            if let Some(roots) = p.get("candidateRoots") {
                let roots = roots.as_array().ok_or_else(|| bad("archive.volumes", "candidateRoots must be a list of absolute folders"))?;
                if roots.len() > 32 {
                    return Err(bad("archive.volumes", "at most 32 candidate roots at a time"));
                }
                for root in roots {
                    let root = root.as_str().map(Path::new).filter(|p| p.is_absolute()).ok_or_else(|| bad("archive.volumes", "candidateRoots must be absolute paths"))?;
                    candidates.push(root.to_path_buf());
                }
            }
            Ok(crate::archive::inventory::volumes(s, inspect, &candidates))
        }),
        cmd!(read "archive.storage", "Archive Storage", [], None, "{by?: volume|folder|kind|flag, inspectPaths?: 1..1000} → {groups, total, physicalBytes, reclaimableBytes}", native, |s,p| {
            let by = optional(p,"by","archive.storage")?.unwrap_or("volume");
            if !matches!(by, "volume" | "folder" | "kind" | "flag") {
                return Err(bad("archive.storage", "by must be volume, folder, kind or flag"));
            }
            let inspect = p.get("inspectPaths").map(|n| {
                n.as_u64().filter(|n| (1..=1000).contains(n)).map(|n| n as usize).ok_or_else(|| bad("archive.storage", "inspectPaths must be 1..1000"))
            }).transpose()?;
            Ok(crate::archive::inventory::storage(s, by, inspect))
        }),
        cmd!(read "library.backupPoints", "Library Earlier States", [], None, "{path?: library folder} → [points]", always, |s, p| {
            Ok(json!(s.backup_points(optional(p, "path", "library.backupPoints")?.map(Path::new))?))
        }),
        cmd!(read "library.previewPoint", "Preview Library State", [], None, "{point} → {photos}", has_library, |s,p| {
            Ok(json!({"photos": s.preview_backup_point(string(p,"point","library.previewPoint")?)?}))
        }),
        cmd!(query "library.restorePoint", "Restore Library State", [], None, "{point, confirm:true} → {photos}", native, |s,p| {
            confirm(p, "library.restorePoint")?;
            Ok(json!({"photos": s.restore_backup_point(Some(string(p,"point","library.restorePoint")?), None)?}))
        }),
        cmd!(query "library.openMended", "Open Damaged Library", [], None, "{path, confirm:true} → {lost, failed}", always, |s,p| {
            confirm(p,"library.openMended")?;
            let report = s.open_mended_library(Path::new(string(p,"path","library.openMended")?))?;
            Ok(json!({"lost":report.lost,"failed":report.failed}))
        }),
        cmd!(query "library.backupNow", "Back Up Catalog", [], None, "{directory: new, empty, or this library’s backup folder} → {backup, catalogOnly}", native, |s,p| {
            crate::archive::backup::backup_now(s, Path::new(string(p,"directory","library.backupNow")?))
        }),
        cmd!(query "library.backups", "Catalog Backups", [], None, "{directory} → [points]", always, |_,p| {
            Ok(json!(crate::archive::backup::backups(Path::new(string(p,"directory","library.backups")?))?))
        }),
        cmd!(query "library.verifyBackup", "Verify Catalog Backup", [], None, "{directory, point?} → {verified, photos, catalogOnly}", always, |_,p| {
            crate::archive::backup::verify(Path::new(string(p,"directory","library.verifyBackup")?), optional(p,"point","library.verifyBackup")?)
        }),
        cmd!(query "library.restoreBackup", "Restore Catalog Backup", [], None, "{directory, point?, confirm:true} → {photos, catalogOnly}", native, |s,p| {
            confirm(p,"library.restoreBackup")?;
            crate::archive::backup::restore(s, Path::new(string(p,"directory","library.restoreBackup")?), optional(p,"point","library.restoreBackup")?)
        }),
    ]
}
