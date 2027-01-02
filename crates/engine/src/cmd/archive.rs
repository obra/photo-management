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
        Err(bad(command, "confirm:true is required for this archive action"))
    }
}

fn bounded(params: &Value, key: &str, default: u64, max: u64, command: &str) -> Result<u64> {
    match params.get(key) {
        None => Ok(default),
        Some(v) => v.as_u64().filter(|v| *v > 0 && *v <= max).ok_or_else(|| bad(command, format!("{key} must be between 1 and {max}"))),
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "archive.cleanupPlan", "Preview Archive Cleanup", [], None, "{ids?: [rejected photo ids]} → exact catalog preview; no execution", native, |s,p| {
            let ids=match p.get("ids") {
                None=>None,
                Some(Value::Array(ids))=>Some(ids.iter().map(|v|v.as_u64().map(lightcraft_catalog::PhotoId).ok_or_else(||bad("archive.cleanupPlan","ids must be photo numbers"))).collect::<Result<std::collections::BTreeSet<_>>>()?),
                Some(_)=>return Err(bad("archive.cleanupPlan","ids must be a list of photo numbers")),
            };
            crate::archive::cleanup::preview(s,ids)
        }),
        #[cfg(target_os = "linux")]
        cmd!(query "archive.prepareCleanup", "Prepare Managed Quarantine", [], None, "{plan,confirm:true} → physically bound immutable plan; no file moves", native, |s,p| {
            confirm(p,"archive.prepareCleanup")?;
            crate::archive::cleanup::execution::prepare(s,string(p,"plan","archive.prepareCleanup")?)
        }),
        #[cfg(target_os = "linux")]
        cmd!(query "archive.cleanup", "Quarantine Rejected Managed Originals", [], None, "{plan,to:quarantine,confirm:true} → durable receipt; no permanent delete", native, |s,p| {
            confirm(p,"archive.cleanup")?;
            if string(p,"to","archive.cleanup")?!="quarantine" { return Err(bad("archive.cleanup","only managed quarantine is supported")); }
            crate::archive::cleanup::execution::execute(s,string(p,"plan","archive.cleanup")?)
        }),
        #[cfg(target_os = "linux")]
        cmd!(query "archive.putBack", "Restore Quarantined Originals", [], None, "{receipt,confirm:true} → restore without overwriting", native, |s,p| {
            confirm(p,"archive.putBack")?;
            crate::archive::cleanup::execution::put_back(s,string(p,"receipt","archive.putBack")?)
        }),
        #[cfg(target_os = "linux")]
        cmd!(query "archive.receipts", "List Archive Quarantine Receipts", [], None, "{} → durable receipts and observed locations", native, |s,_| {
            crate::archive::cleanup::execution::receipts(s)
        }),
        cmd!(query "archive.verify", "Verify Archive Files", [], None, "{action?: state|start|pump|poll|cancel|history|prune, scope?: all|[photo ids], confirm?: true, maxFiles?: 1..256, maxBytes?: 1..8589934592, waitMs?: 0..2000, runs?: [archived run ids]}", native, |s,p| {
            let action=optional(p,"action","archive.verify")?.unwrap_or("state");
            match action {
                "state"=>crate::archive::verify::state(s),
                "start"=>{
                    confirm(p,"archive.verify")?;
                    let scope=match p.get("scope") {
                        Some(Value::String(v)) if v=="all"=>None,
                        Some(Value::Array(ids))=>{
                            let ids=ids.iter().map(|v|v.as_u64().map(lightcraft_catalog::PhotoId).ok_or_else(||bad("archive.verify","scope ids must be photo numbers"))).collect::<Result<std::collections::BTreeSet<_>>>()?;
                            Some(ids)
                        }
                        _=>return Err(bad("archive.verify","explicit scope all or a list of photo ids is required")),
                    };
                    crate::archive::verify::start(s,scope)
                }
                "pump"|"resume"=>{
                    confirm(p,"archive.verify")?;
                    let files=bounded(p,"maxFiles",64,256,"archive.verify")? as usize;
                    let bytes=bounded(p,"maxBytes",64<<20,8<<30,"archive.verify")?;
                    let wait=p.get("waitMs").map(|v|v.as_u64().filter(|v|*v<=2000).ok_or_else(||bad("archive.verify","waitMs must be between 0 and 2000"))).transpose()?.unwrap_or(0);
                    crate::archive::verify::pump(s,files,bytes,wait)
                }
                "cancel"=>Ok(crate::archive::verify::cancel(s)),
                "poll"=>crate::archive::verify::poll(s,0),
                "history"=>crate::archive::verify::history(s),
                "prune"=>{
                    confirm(p,"archive.verify")?;
                    let ids=p.get("runs").and_then(Value::as_array).ok_or_else(||bad("archive.verify","runs must name archived run ids"))?.iter().map(|v|v.as_str().map(str::to_owned).ok_or_else(||bad("archive.verify","run ids must be strings"))).collect::<Result<std::collections::BTreeSet<_>>>()?;
                    crate::archive::verify::prune(s,ids)
                }
                _=>Err(bad("archive.verify","action must be state, start, pump, poll, cancel, history or prune")),
            }
        }),
        cmd!(query "archive.duplicates", "Archive Duplicate Candidates", [], None, "{kind?: bytes, ids?: [two photo ids], confirm?: true, maxBytes?: 1..8589934592}", native, |s,p| {
            let by=optional(p,"kind","archive.duplicates")?.unwrap_or("bytes");
            if by!="bytes" { return Err(bad("archive.duplicates","picture similarity is not yet qualified")); }
            if let Some(ids)=p.get("ids") {
                confirm(p,"archive.duplicates")?;
                let ids=ids.as_array().filter(|a|a.len()==2).ok_or_else(||bad("archive.duplicates","choose exactly two photo ids"))?;
                let id=|v:&Value|v.as_u64().map(lightcraft_catalog::PhotoId).ok_or_else(||bad("archive.duplicates","photo ids must be numbers"));
                let max=bounded(p,"maxBytes",128<<20,8<<30,"archive.duplicates")?;
                return crate::archive::verify::confirm_pair(s,[id(&ids[0])?,id(&ids[1])?],max);
            }
            crate::archive::verify::duplicates(s)
        }),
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
            let by = crate::archive::inventory::GroupBy::parse(by).ok_or_else(|| bad("archive.storage", "by must be volume, folder, kind or flag"))?;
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
        cmd!(query "library.restorePoint", "Restore Library State", [], None, "{point, confirm:true} → {photos, retainedPoint, catalogOnly}", native, |s,p| {
            confirm(p, "library.restorePoint")?;
            let (photos, retained_point) = s.restore_backup_point(Some(string(p,"point","library.restorePoint")?), None)?;
            Ok(json!({"photos":photos, "retainedPoint":retained_point, "catalogOnly":true}))
        }),
        cmd!(query "library.openMended", "Open Damaged Library", [], None, "{path, confirm:true} → {lost, failed}", always, |s,p| {
            confirm(p,"library.openMended")?;
            let report = s.open_mended_library(Path::new(string(p,"path","library.openMended")?))?;
            Ok(json!({"lost":report.lost,"failed":report.failed}))
        }),
        cmd!(query "library.backupNow", "Back Up Catalog", [], None, "{directory: new, empty, or this library’s backup folder, background?: false} → {backup, catalogOnly} or {running}", native, |s,p| {
            let directory=Path::new(string(p,"directory","library.backupNow")?);
            if p.get("background").and_then(Value::as_bool)==Some(true) {
                crate::archive::backup::backup_background(s,directory)
            } else {
                crate::archive::backup::backup_now(s,directory)
            }
        }),
        cmd!(query "library.backupState", "Catalog Backup Progress", [], None, "{waitMs?: 0..2000} → {running, backup?}", always, |s,p| {
            let wait=p.get("waitMs").map(|v|v.as_u64().filter(|v|*v<=2000).ok_or_else(||bad("library.backupState","waitMs must be between 0 and 2000"))).transpose()?.unwrap_or(0);
            crate::archive::backup::backup_state(s,wait)
        }),
        cmd!(query "library.backupSchedule", "Schedule Catalog Backups", [], None, "{action?: state|set|disable, directory?: existing owned backup folder, intervalHours?: 1..744, confirm?: true}", native, |s,p| {
            match optional(p,"action","library.backupSchedule")?.unwrap_or("state") {
                "state"=>Ok(crate::archive::schedule::state(s)),
                "set"=>{
                    confirm(p,"library.backupSchedule")?;
                    let hours=bounded(p,"intervalHours",24,744,"library.backupSchedule")?;
                    let directory=Path::new(string(p,"directory","library.backupSchedule")?);
                    crate::archive::schedule::configure(s,directory,hours)
                }
                "disable"=>crate::archive::schedule::disable(s),
                _=>Err(bad("library.backupSchedule","action must be state, set or disable")),
            }
        }),
        cmd!(read "library.backupPins", "Retained Backup Source Pins", [], None, "{} → {pins}; retained pins can prevent segment reclamation", native, |s,_| {
            Ok(json!({"pins":s.catalog_backup_pins()?,"note":"A retained pin may belong to an interrupted backup; release only after verifying no reader remains."}))
        }),
        cmd!(query "library.releaseBackupPin", "Release Abandoned Backup Source Pin", [], None, "{pin, confirm:true}; removes only the pin, allowing later retention cleanup", native, |s,p| {
            confirm(p,"library.releaseBackupPin")?;
            s.release_catalog_backup_pin(string(p,"pin","library.releaseBackupPin")?)?;
            Ok(json!({"released":true,"pointRemoved":false}))
        }),
        cmd!(query "library.backups", "Catalog Backups", [], None, "{directory} → [points]", always, |_,p| {
            Ok(json!(crate::archive::backup::backups(Path::new(string(p,"directory","library.backups")?))?))
        }),
        cmd!(query "library.verifyBackup", "Verify Catalog Backup", [], None, "{directory, point?} → {verified, photos, catalogOnly, pendingXmpInPoint}", always, |_,p| {
            crate::archive::backup::verify(Path::new(string(p,"directory","library.verifyBackup")?), optional(p,"point","library.verifyBackup")?)
        }),
        cmd!(query "library.restoreBackup", "Restore Catalog Backup", [], None, "{directory, point?, confirm:true} → {photos, catalogOnly, retiredPendingXmpFromPoint}", native, |s,p| {
            confirm(p,"library.restoreBackup")?;
            crate::archive::backup::restore(s, Path::new(string(p,"directory","library.restoreBackup")?), optional(p,"point","library.restoreBackup")?)
        }),
    ]
}
