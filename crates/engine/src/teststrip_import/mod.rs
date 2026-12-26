//! In-place import of confirmed decisions from the older Swift Teststrip.
//! Preview creates no records, IDs or sidecars. Apply repeats the plan and
//! commits one undoable catalog batch, without modifying either original files
//! or the old SQLite catalog.
mod reader;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::ingest::{
    Reading,
    disk::{Disk, Files},
};
use crate::{EngineError, Result, Session};
use lightcraft_catalog::{Album, AlbumId, ColorLabel, ConfirmedPerson, Filter, Flag, Op, Photo, PhotoId, Source};
use lightcraft_geom::Orientation;
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

const COMMAND: &str = "library.importTeststrip";
fn bad(msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: COMMAND.into(), msg: msg.into() }
}

pub(crate) fn default_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let base = std::env::var_os("TESTSTRIP_APPLICATION_SUPPORT_DIRECTORY")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support")))?;
        Some(base.join("Teststrip/catalog.sqlite"))
    }
    #[cfg(not(target_os = "macos"))]
    None
}
fn path_key(path: &str) -> String {
    let normalized = path.nfc().collect::<String>();
    if cfg!(windows) { normalized.replace('\\', "/").to_lowercase() } else { normalized }
}
/// NFC is only an index, not a claim that two differently spelled paths
/// resolve to the same entry. Some case-sensitive volumes retain both names.
fn same_normalized_entry(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if crate::walk::same_link(Path::new(a), Path::new(b)) {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if path_key(a) == path_key(b)
            && let (Ok(x), Ok(y)) = (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b))
        {
            return (x.dev(), x.ino()) == (y.dev(), y.ino());
        }
    }
    false
}
fn name_key(path: &str) -> String {
    Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or_default().nfc().collect::<String>().to_lowercase()
}
fn old_rotation(rotation: i32) -> Orientation {
    match rotation.rem_euclid(360) {
        90 => Orientation::Rotate90,
        180 => Orientation::Rotate180,
        270 => Orientation::Rotate270,
        _ => Orientation::Normal,
    }
}
fn nonempty(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

/// Old raw/JPEG bonds used a shared decision in many workflows. Propagate an
/// explicitly confirmed value only into the empty side, never over a conflicting
/// confirmed value. The actual source paths and new raw/JPEG pairing stay independent.
fn carry_bonds(assets: &mut [reader::Asset], warnings: &mut Vec<String>) {
    let ids: HashMap<String, usize> = assets.iter().enumerate().map(|(i, a)| (a.id.clone(), i)).collect();
    let mut pairs = HashSet::new();
    for i in 0..assets.len() {
        let Some(j) = assets[i].bond.as_ref().and_then(|id| ids.get(id)).copied() else {
            continue;
        };
        if i == j || !pairs.insert((i.min(j), i.max(j))) {
            continue;
        }
        let (left, right) = assets.split_at_mut(i.max(j));
        let (a, b) = (&mut left[i.min(j)], &mut right[0]);
        macro_rules! carry {
            ($field:ident) => {
                match (&a.metadata.$field, &b.metadata.$field) {
                    (Some(x), None) => b.metadata.$field = Some(x.clone()),
                    (None, Some(y)) => a.metadata.$field = Some(y.clone()),
                    (Some(x), Some(y)) if x != y => {
                        warnings.push(format!("bond {} / {}: conflicting {} kept separately", a.id, b.id, stringify!($field)))
                    }
                    _ => {}
                }
            };
        }
        if a.metadata.rating == Some(0) {
            a.metadata.rating = None;
        }
        if b.metadata.rating == Some(0) {
            b.metadata.rating = None;
        }
        carry!(rating);
        carry!(flag);
        carry!(color_label);
    }
}

fn project(s: &Session, p: &mut Photo, asset: &reader::Asset, people: &[ConfirmedPerson], update_existing: bool, new: bool) {
    let m = &asset.metadata;
    if let Some(r) = m.rating.filter(|r| *r <= 5)
        && (new || update_existing || p.rating == 0)
    {
        p.rating = r;
    }
    if let Some(flag) = m.flag.as_deref().and_then(Flag::parse)
        && (new || update_existing || p.flag == Flag::None)
    {
        p.flag = flag;
    }
    if let Some(label) = m.color_label.as_deref().and_then(ColorLabel::parse)
        && (new || update_existing || p.label.is_none())
    {
        p.label = Some(label);
    }
    for (dest, source) in [(&mut p.meta.caption, &m.caption), (&mut p.meta.creator, &m.creator), (&mut p.meta.copyright, &m.copyright)] {
        if let Some(text) = nonempty(source)
            && (new || update_existing || dest.trim().is_empty())
        {
            *dest = text.to_owned();
        }
    }
    let mut keywords: HashSet<String> = p.meta.keywords.iter().map(|v| v.to_lowercase()).collect();
    for word in &m.keywords {
        let word = word.trim();
        if !word.is_empty() && s.catalog.check_keyword_name(word).is_ok() && keywords.insert(word.to_lowercase()) {
            p.meta.keywords.push(word.to_owned());
        }
    }
    for person in people {
        if !p.meta.confirmed_people.iter().any(|old| old.source_id == person.source_id) {
            p.meta.confirmed_people.push(person.clone());
        }
    }
    if let Some(rotation) = asset.rotation
        && (new || update_existing || !p.is_edited())
    {
        let orientation = old_rotation(rotation);
        if p.develop.orientation != orientation {
            Arc::make_mut(&mut p.develop).orientation = orientation;
            p.edited = Some((s.clock)());
        }
    }
}

fn decisions(p: &Photo) -> Value {
    json!({"rating":p.rating,"flag":p.flag,"label":p.label,"caption":p.meta.caption,
        "creator":p.meta.creator,"copyright":p.meta.copyright,"keywords":p.meta.keywords,
        "people":p.meta.confirmed_people,"rotation":p.develop.orientation})
}
fn changed_ops(old: &Photo, new: &Photo) -> (Vec<Op>, Vec<&'static str>) {
    let mut ops = Vec::new();
    let mut fields = Vec::new();
    let id = old.id;
    if old.rating != new.rating {
        ops.push(Op::SetRating { id, rating: new.rating });
        fields.push("rating");
    }
    if old.flag != new.flag {
        ops.push(Op::SetFlag { id, flag: new.flag });
        fields.push("flag");
    }
    if old.label != new.label {
        ops.push(Op::SetLabel { id, label: new.label });
        fields.push("label");
    }
    if old.meta != new.meta {
        ops.push(Op::SetMeta { id, meta: Box::new(new.meta.clone()) });
        if old.meta.caption != new.meta.caption {
            fields.push("caption");
        }
        if old.meta.creator != new.meta.creator {
            fields.push("creator");
        }
        if old.meta.copyright != new.meta.copyright {
            fields.push("copyright");
        }
        if old.meta.keywords != new.meta.keywords {
            fields.push("keywords");
        }
        if old.meta.confirmed_people != new.meta.confirmed_people {
            fields.push("people");
        }
    }
    if old.develop != new.develop {
        ops.push(Op::SetDevelop { id, settings: Arc::clone(&new.develop), label: "Import Teststrip rotation".into(), edited: new.edited.clone() });
        fields.push("rotation");
    }
    (ops, fields)
}

fn static_members(set: &reader::Set) -> Option<Vec<String>> {
    let v = set.membership.get("manual").or_else(|| set.membership.get("snapshot"))?;
    let list = v.get("_0")?.as_array()?;
    list.iter().map(|id| id.as_str().or_else(|| id.get("rawValue").and_then(Value::as_str)).map(str::to_owned)).collect()
}
fn dynamic_filter(set: &reader::Set) -> Option<Filter> {
    let predicates = set.membership.get("dynamic")?.get("_0")?.get("predicates")?.as_array()?;
    let mut filter = Filter::default();
    for p in predicates {
        let map = p.as_object()?;
        if map.len() != 1 {
            return None;
        }
        let (kind, data) = map.iter().next()?;
        let data = data.get("_0")?;
        match kind.as_str() {
            "ratingAtLeast" => {
                let rating = u8::try_from(data.as_u64()?).ok()?;
                if rating > 5 {
                    return None;
                }
                filter.rating = filter.rating.max(rating);
            }
            "flag" => {
                let f = Flag::parse(data.as_str()?)?;
                if filter.flag.is_some_and(|old| old != f) {
                    return None;
                }
                filter.flag = Some(f);
            }
            "colorLabel" => {
                let l = ColorLabel::parse(data.as_str()?)?;
                if filter.label.is_some_and(|old| old != l) {
                    return None;
                }
                filter.label = Some(l);
            }
            // Only predicates whose matching semantics are known to agree are translated.
            _ => return None,
        }
    }
    Some(filter)
}

#[derive(Default)]
struct Totals {
    matched: usize,
    quick_matched: usize,
    added: usize,
    changed: usize,
    preserved: usize,
    missing: usize,
    failed: usize,
    sets: usize,
    untranslatable_sets: usize,
}
struct Plan {
    ops: Vec<Op>,
    report: Value,
}

/// Preserve the legacy set and ingest-batch membership as distinct albums, adding
/// only exact supported memberships and leaving earlier imported albums intact.
fn plan_albums(
    catalog: &lightcraft_catalog::Catalog,
    old: &mut reader::OldCatalog,
    by_old: &HashMap<String, PhotoId>,
    ops: &mut Vec<Op>,
    totals: &mut Totals,
    mut detail: impl FnMut(Value),
) -> Result<usize> {
    let mut album_names: HashSet<String> = catalog.albums().map(|album| album.name.to_lowercase()).collect();
    let mut album_id = catalog.next_album_id().0;
    for set in &old.sets {
        let name = format!("{} (Teststrip {})", set.name, set.id);
        if album_names.contains(&name.to_lowercase()) {
            old.warnings.push(format!("{}: an earlier imported album is preserved; rerun does not replace its membership", name));
            continue;
        }
        let mut album = Album::new(AlbumId(album_id), name.clone());
        if let Some(members) = static_members(set) {
            let mut seen = HashSet::new();
            album.photos = members.iter().filter_map(|id| by_old.get(id).copied()).filter(|id| seen.insert(*id)).collect();
            album.photo_order = album.photos.clone();
            if album.photos.len() != members.len() {
                old.warnings.push(format!("{}: some members were not imported", set.name));
            }
        } else if let Some(filter) = dynamic_filter(set) {
            album.smart = Some(Box::new(filter));
        } else {
            totals.untranslatable_sets += 1;
            old.warnings.push(format!("{}: old saved query cannot be translated exactly", set.name));
            continue;
        }
        album_id = album_id.checked_add(1).ok_or_else(|| bad("album ID space exhausted"))?;
        album_names.insert(name.to_lowercase());
        totals.sets += 1;
        detail(json!({"set":set.id,"action":"album","name":name,"members":album.photos.len(),"smart":album.is_smart()}));
        ops.push(Op::AddAlbum { album });
    }
    // The old app stored ingest output as sets, not a numeric ingest id.
    // Reconstruct only explicit static membership as separate batch albums;
    // never invent ledger IDs or infer membership from nearby timestamps.
    let mut batch_count = 0;
    for (id, title, set_ids) in &old.batches {
        let name = format!("{} (Teststrip import {})", title, id);
        if album_names.contains(&name.to_lowercase()) {
            old.warnings.push(format!("{}: an earlier imported album is preserved; rerun does not replace its membership", name));
            continue;
        }
        let mut seen = HashSet::new();
        let mut members = Vec::new();
        for set_id in set_ids {
            if let Some(set) = old.sets.iter().find(|s| &s.id == set_id)
                && let Some(ids) = static_members(set)
            {
                members.extend(ids.iter().filter_map(|id| by_old.get(id).copied()).filter(|id| seen.insert(*id)));
            }
        }
        if members.is_empty() {
            old.warnings.push(format!("{title}: old ingest batch has no recoverable static members"));
            continue;
        }
        let mut album = Album::new(AlbumId(album_id), name.clone());
        album_id = album_id.checked_add(1).ok_or_else(|| bad("album ID space exhausted"))?;
        album.photos = members;
        album.photo_order = album.photos.clone();
        album_names.insert(name.to_lowercase());
        batch_count += 1;
        detail(json!({"batch":id,"action":"album","name":name,"members":album.photos.len()}));
        ops.push(Op::AddAlbum { album });
    }
    Ok(batch_count)
}

fn exact_path_conflicts(
    s: &Session,
    exact: Option<&[PhotoId]>,
    old_quick: Option<&str>,
    library: Option<&crate::walk::LibraryFolder<'_>>,
    disk: &Files,
) -> bool {
    exact.is_some_and(|ids| {
        ids.len() == 1
            && old_quick.is_some_and(|old| {
                let Some(current) = s.catalog.photo(ids[0]) else {
                    return false;
                };
                if let Some(stored) = &current.quick_hash {
                    return !stored.eq_ignore_ascii_case(old);
                }
                // Older ordinary imports may have a full content hash but no
                // compatible quick identity. A reused pathname isn't enough.
                let Source::File { path } = &current.source else {
                    return true;
                };
                let path = Path::new(path);
                if library.is_some_and(|lib| lib.keeps_file_out(path)) {
                    return true;
                }
                let Ok(before) = disk.stat(path) else {
                    return true;
                };
                let Ok(probe) = disk.probe(path, &Reading::default()) else {
                    return true;
                };
                !probe.quick_hash.eq_ignore_ascii_case(old) || disk.stat(path).ok() != Some(before)
            })
    })
}

fn plan(
    s: &Session,
    path: &Path,
    update_existing: bool,
    offset: usize,
    limit: usize,
    library_dir: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<Plan> {
    if cancel.load(Ordering::Relaxed) {
        return Err(bad("import preview cancelled"));
    }
    let mut old = reader::read(path).map_err(bad)?;
    carry_bonds(&mut old.assets, &mut old.warnings);
    let mut names = HashMap::<String, usize>::new();
    for person in old.people.values() {
        *names.entry(person.to_lowercase()).or_default() += 1;
    }
    let mut names: Vec<_> = names.into_iter().collect();
    names.sort_unstable();
    for (name, count) in names {
        if count > 1 {
            old.warnings.push(format!("{count} old people share the name {name}; source IDs retained, People view groups that name"));
        }
    }
    let mut by_path: HashMap<String, Vec<PhotoId>> = HashMap::new();
    let mut by_folded: HashMap<String, Vec<PhotoId>> = HashMap::new();
    let mut by_quick: HashMap<(String, String), Vec<PhotoId>> = HashMap::new();
    for p in s.catalog.photos().filter(|p| p.copy_of.is_none()) {
        let Source::File { path } = &p.source else {
            continue;
        };
        by_path.entry(path_key(path)).or_default().push(p.id);
        by_folded.entry(path_key(path).to_lowercase()).or_default().push(p.id);
        if let Some(hash) = &p.quick_hash {
            by_quick.entry((hash.to_ascii_lowercase(), name_key(path))).or_default().push(p.id);
        }
    }
    let library = library_dir.map(crate::walk::LibraryFolder::new);
    let disk = Files::default();
    let mut default_denoiser = None;
    let mut next = s.catalog.next_photo_id().0;
    let mut ops = Vec::new();
    let mut by_old: HashMap<String, PhotoId> = HashMap::new();
    let mut assigned = HashSet::new();
    let mut planned_paths: HashMap<PhotoId, String> = HashMap::new();
    let mut details = Vec::new();
    let mut details_count = 0;
    let mut totals = Totals::default();
    macro_rules! detail {
        ($entry:expr $(,)?) => {{
            if details_count >= offset && details.len() < limit {
                details.push($entry);
            }
            details_count += 1;
        }};
    }
    let now = (s.clock)();
    for asset in &old.assets {
        if cancel.load(Ordering::Relaxed) {
            return Err(bad("import preview cancelled"));
        }
        let people: Vec<_> = old
            .members
            .get(&asset.id)
            .into_iter()
            .flatten()
            .filter_map(|id| old.people.get(id).map(|name| ConfirmedPerson { name: name.clone(), source_id: id.clone() }))
            .collect();
        let path_key = path_key(&asset.path);
        let matching_entries = |ids: &Vec<PhotoId>| {
            ids.iter()
                .copied()
                .filter(|id| {
                    s.catalog.photo(*id).is_some_and(|p| matches!(&p.source, Source::File{ path } if same_normalized_entry(path,&asset.path)))
                // A duplicate path newly planned above is not yet in the catalog.
                || planned_paths.get(id).is_some_and(|path|same_normalized_entry(path,&asset.path))
                })
                .collect::<Vec<_>>()
        };
        let exact_matches = by_path.get(&path_key).map(matching_entries).filter(|ids| !ids.is_empty());
        let folded =
            exact_matches.is_none().then(|| by_folded.get(&path_key.to_lowercase())).flatten().map(matching_entries).filter(|ids| !ids.is_empty());
        let exact = exact_matches.as_ref().or(folded.as_ref());
        let quick = asset.quick.as_ref().and_then(|hash| by_quick.get(&(hash.clone(), name_key(&asset.path))));
        let exact_conflict = exact_path_conflicts(s, exact.map(Vec::as_slice), asset.quick.as_deref(), library.as_ref(), &disk);
        let exact = exact.filter(|_| !exact_conflict);
        let matched = exact.or(quick);
        if exact_conflict && matched.is_none() {
            totals.failed += 1;
            detail!(
                json!({"asset":asset.id, "path":asset.path, "action":"refused", "reason":"existing path partial identity differs or could not be verified"}),
            );
            continue;
        }
        if let Some(ids) = matched {
            if ids.len() != 1 || assigned.contains(&ids[0]) {
                totals.failed += 1;
                detail!(
                    json!({"asset": asset.id, "path": asset.path, "action": "ambiguous", "candidates": ids.iter().map(|id| id.0).collect::<Vec<_>>()}),
                );
                continue;
            }
            let id = ids[0];
            let Some(previous) = s.catalog.photo(id) else {
                continue;
            };
            if previous.deleted || previous.local {
                totals.preserved += 1;
                detail!(json!({"asset":asset.id, "path":asset.path, "action":"preserved", "reason":"photo is Recently Deleted or Local"}));
                continue;
            }
            assigned.insert(id);
            by_old.insert(asset.id.clone(), id);
            totals.matched += 1;
            if exact.is_none() {
                totals.quick_matched += 1;
            }
            let mut photo = (**previous).clone();
            project(s, &mut photo, asset, &people, update_existing, false);
            let (added_ops, fields) = changed_ops(previous, &photo);
            if fields.is_empty() {
                totals.preserved += 1;
            } else {
                totals.changed += 1;
            }
            detail!(
                json!({"asset":asset.id, "path":asset.path, "action":if fields.is_empty() {"preserved"} else {"update"}, "id":id.0, "match":if exact.is_some() {"path"} else {"quickHashAndName"}, "fields":fields,"before":decisions(previous),"after":decisions(&photo)}),
            );
            ops.extend(added_ops);
            continue;
        }
        let file = Path::new(&asset.path);
        if library.as_ref().is_some_and(|library| library.keeps_file_out(file)) {
            totals.failed += 1;
            detail!(json!({"asset":asset.id, "path":asset.path, "action":"refused", "reason":"library-managed file"}));
            continue;
        }
        let Ok(stat) = disk.stat(file) else {
            totals.missing += 1;
            detail!(json!({"asset":asset.id, "path":asset.path, "action":"missing"}));
            continue;
        };
        let mut probe = match disk.probe(file, &Reading::default()) {
            Ok(probe) => probe,
            Err(error) => {
                totals.failed += 1;
                detail!(json!({"asset":asset.id,"path":asset.path,"action":"refused","reason":error.why.text()}));
                continue;
            }
        };
        if disk.stat(file).ok() != Some(stat) {
            totals.failed += 1;
            detail!(json!({"asset":asset.id,"path":asset.path,"action":"refused","reason":"file changed during read"}));
            continue;
        }
        // If an older record supplies the partial identity, compare it to the
        // file we actually read. A path reused for another photo isn't a match.
        if asset.quick.as_ref().is_some_and(|expected| *expected != probe.quick_hash) {
            totals.failed += 1;
            detail!(json!({"asset":asset.id,"path":asset.path,"action":"refused","reason":"old partial identity differs from current original"}));
            continue;
        }
        // The same embedded metadata path as ordinary archive ingest. Do not
        // guess shared-stem XMP ownership from an incomplete legacy catalog;
        // older confirmed metadata remains the authoritative portable decisions.
        let (sidecar, _) = crate::import::import_sidecar(&asset.path, &mut probe.info, None, s.xmp.region_frame, false);
        let id = PhotoId(next);
        next = next.checked_add(1).ok_or_else(|| bad("photo ID space exhausted"))?;
        let mut photo = crate::import::photo_in_place(
            s,
            id,
            asset.path.clone(),
            probe.info,
            sidecar,
            &Default::default(),
            asset.imported.as_deref().unwrap_or(&now),
        );
        photo.quick_hash = Some(probe.quick_hash);
        photo.modified = stat.modified;
        project(s, &mut photo, asset, &people, update_existing, true);
        s.pin_import_denoisers(&mut photo, &mut default_denoiser);
        by_old.insert(asset.id.clone(), id);
        by_folded.entry(path_key.to_lowercase()).or_default().push(id);
        by_path.entry(path_key).or_default().push(id);
        planned_paths.insert(id, asset.path.clone());
        assigned.insert(id);
        totals.added += 1;
        detail!(
            json!({"asset":asset.id, "path":asset.path, "action":"add", "id":id.0,"format":photo.format,"width":photo.width,"height":photo.height,"bytes":photo.file_size,"after":decisions(&photo)})
        );
        ops.push(Op::AddPhoto { photo: Box::new(photo) });
    }
    let batch_count = plan_albums(&s.catalog, &mut old, &by_old, &mut ops, &mut totals, |entry| detail!(entry))?;
    Ok(Plan {
        ops,
        report: json!({
            "source": path, "assets": old.assets.len(), "matched": totals.matched, "quickMatched": totals.quick_matched,
            "added": totals.added, "changed": totals.changed, "preserved": totals.preserved,
            "missing": totals.missing, "failed": totals.failed, "albums": totals.sets,
            "untranslatableSets": totals.untranslatable_sets, "importBatches": batch_count, "details": details, "detailsCount": details_count,
            "detailsOffset": offset, "warnings": old.warnings,
        }),
    })
}

fn apply_plan(s: &mut Session, plan: Plan) -> Result<Value> {
    let Plan { ops, mut report } = plan;
    if !ops.is_empty() {
        s.skip_auto_write = true;
        let before = s.commits;
        let applied = s.commit_keeping_wb("Import Teststrip", Op::Batch { ops });
        if s.commits != before
            && let Some(step) = s.undo.last_mut()
        {
            step.leave_sidecars = true;
        }
        applied?;
    }
    report["preview"] = json!(false);
    Ok(report)
}

/// A fully planned, read-only migration against one opening and catalog revision.
/// The owner thread alone can commit it.
pub struct PreparedImport {
    plan: Plan,
    library_generation: u64,
    revision: u64,
}
impl PreparedImport {
    pub fn report(&self) -> &Value {
        &self.plan.report
    }
}

/// Snapshot the import settings and catalog, not the live session. The returned
/// closure opens the old database and probes referenced originals on a worker.
pub fn prepare_job(
    s: &Session,
    path: PathBuf,
    update_existing: bool,
    offset: usize,
    limit: usize,
) -> impl FnOnce(&AtomicBool) -> Result<PreparedImport> + Send + 'static {
    let catalog = s.catalog.clone();
    let library_generation = s.library_generation();
    let revision = s.catalog.revision;
    let dir = s.library.as_ref().filter(|l| l.on_disk).map(|l| l.dir.clone());
    let defaults = s.import_defaults.clone();
    let presets = s.presets.clone();
    let metadata = s.metadata_presets.clone();
    let luts = s.lut_profiles.clone();
    let model_dir = s.denoise.models_dir.clone();
    let xmp = s.xmp;
    let now = (s.clock)();
    move |cancel| {
        let mut detached = Session::new();
        detached.catalog = catalog;
        detached.import_defaults = defaults;
        detached.presets = presets;
        detached.metadata_presets = metadata;
        detached.lut_profiles = luts;
        detached.denoise.models_dir = model_dir;
        detached.xmp = xmp;
        detached.clock = Box::new(move || now.clone());
        let mut plan = plan(&detached, &path, update_existing, offset, limit, dir.as_deref(), cancel)?;
        plan.report["preview"] = json!(true);
        Ok(PreparedImport { plan, library_generation, revision })
    }
}

/// Apply a prepared plan only to its original open library and unchanged revision.
/// All original/SQLite I/O was performed before this call.
pub fn apply_prepared(s: &mut Session, prepared: PreparedImport) -> Result<Value> {
    if s.library_generation() != prepared.library_generation || s.catalog.revision != prepared.revision {
        return Err(bad("the library changed while the import was previewed; preview again"));
    }
    s.execute_fn(COMMAND, |s| apply_plan(s, prepared.plan))
}

pub(crate) fn run(s: &mut Session, path: &Path, preview: bool, update_existing: bool, offset: usize, limit: usize) -> Result<Value> {
    let dir = s.library.as_ref().filter(|l| l.on_disk).map(|l| l.dir.as_path());
    let mut prepared = plan(s, path, update_existing, offset, limit, dir, &AtomicBool::new(false))?;
    if preview {
        prepared.report["preview"] = json!(true);
        Ok(prepared.report)
    } else {
        apply_plan(s, prepared)
    }
}

#[cfg(test)]
mod tests;
