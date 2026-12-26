//! Preview only: exact requested rejected records, all catalog references to their stored paths,
//! and companion warnings. It never changes a catalog record or moves anything on disk.
use std::collections::{BTreeMap, BTreeSet};

use lightcraft_catalog::{Catalog, Flag, FsStore, PhotoId, Source, Store};
use serde::Serialize;
use serde_json::{Value, json};

use super::{
    inventory::{Root, root},
    verify::{locked_store, token},
};
use crate::{EngineError, Result, Session, ingest};

#[cfg(target_os = "linux")]
pub(crate) mod execution;

pub const DIRECTORY: &str = "archive-cleanup";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Reference {
    id: PhotoId,
    selected: bool,
    flag: Flag,
    rating: u8,
    edited: bool,
    deleted: bool,
    local: bool,
    virtual_copy_of: Option<PhotoId>,
    people: Vec<String>,
    companion_group: Vec<PhotoId>,
    size: u64,
    modified: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    managed_copy: Option<Box<lightcraft_catalog::ManagedCopyPublication>>,
    xmp_pending: Option<u64>,
    content_hash: Option<String>,
    imported: String,
    root: Root,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FilePlan {
    path: String,
    references: Vec<Reference>,
    recorded_bytes: u64,
    omitted_references: Vec<PhotoId>,
    omitted_companions: Vec<PhotoId>,
    only_known_catalog_path_for_people: Vec<String>,
    warnings: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Draft {
    ids: BTreeSet<PhotoId>,
    files: Vec<FilePlan>,
    non_file: Vec<PhotoId>,
    revision: u64,
    recorded_path_bytes: u64,
}

fn plan(catalog: &Catalog, requested: Option<BTreeSet<PhotoId>>, imports: &BTreeMap<u32, ingest::ArchiveMarks>) -> Result<Draft> {
    let ids = requested.unwrap_or_else(|| catalog.photos().filter(|p| p.in_library() && p.flag == Flag::Reject).map(|p| p.id).collect());
    let mut selected = BTreeSet::new();
    let mut non_file = Vec::new();
    for &id in &ids {
        let p = catalog
            .photo(id)
            .filter(|p| p.in_library() && p.flag == Flag::Reject)
            .ok_or_else(|| EngineError::Other(format!("photo {} is not a rejected library photo", id.0)))?;
        match &p.source {
            Source::File { path } => {
                selected.insert(path.clone());
            }
            _ => non_file.push(id),
        }
    }
    let mut all_people = BTreeMap::<String, BTreeSet<String>>::new();
    let mut files = BTreeMap::<String, Vec<Reference>>::new();
    for p in catalog.photos() {
        let Source::File { path } = &p.source else { continue };
        let mut people: Vec<_> = p.people().into_iter().map(str::to_owned).collect();
        people.sort_unstable();
        if p.in_library() {
            for person in &people {
                all_people.entry(person.to_lowercase()).or_default().insert(path.clone());
            }
        }
        if !selected.contains(path) {
            continue;
        }
        let shown = catalog.shown_for(p.id);
        let companions = catalog.companions(shown);
        let mut companion_group: Vec<_> = std::iter::once(shown).chain(companions.iter().copied()).collect();
        companion_group.sort_unstable();
        companion_group.dedup();
        files.entry(path.clone()).or_default().push(Reference {
            id: p.id,
            selected: ids.contains(&p.id),
            flag: p.flag,
            rating: p.rating,
            edited: p.is_edited(),
            deleted: p.deleted,
            local: p.local,
            virtual_copy_of: p.copy_of,
            people,
            companion_group,
            size: p.file_size,
            modified: p.modified,
            managed_copy: p.managed_copy.clone(),
            xmp_pending: catalog.xmp_pending(p.id),
            content_hash: p.content_hash.clone(),
            imported: p.imported.clone(),
            root: root(p, imports),
        });
    }
    let files: Vec<_> = files
        .into_iter()
        .map(|(path, references)| {
            let omitted_references: Vec<_> = references.iter().filter(|r| !r.selected).map(|r| r.id).collect();
            let omitted_companions: BTreeSet<_> =
                references.iter().flat_map(|r| r.companion_group.iter().copied()).filter(|id| !ids.contains(id)).collect();
            let only_known_catalog_path_for_people: BTreeSet<_> = references
                .iter()
                .flat_map(|r| r.people.iter())
                .filter(|name| all_people.get(&name.to_lowercase()).is_some_and(|paths| paths.len() == 1))
                .cloned()
                .collect();
            let recorded_bytes = references.iter().map(|r| r.size).max().unwrap_or_default();
            // These are explicit blockers, not removal authorization. Raw/JPEG pairs, virtual copies,
            // case-folding aliases and hard links still require independently verified physical identity.
            let mut warnings = vec!["lastCopyUnknown", "physicalIdentityUnverified", "cleanupPreparationRequired"];
            if !omitted_references.is_empty() {
                warnings.push("otherCatalogReferences");
            }
            if !omitted_companions.is_empty() {
                warnings.push("unselectedCompanions");
            }
            if !only_known_catalog_path_for_people.is_empty() {
                warnings.push("onlyKnownCatalogPathForNamedPerson");
            }
            if references.iter().any(|r| r.rating > 0) {
                warnings.push("rated");
            }
            if references.iter().any(|r| r.xmp_pending.is_some()) {
                warnings.push("automaticXmpPending");
            }
            if references.iter().any(|r| r.edited) {
                warnings.push("edited");
            }
            if references.iter().any(|r| r.flag != Flag::Reject) {
                warnings.push("notAllReferencesRejected");
            }
            if references.iter().any(|r| r.root.mark.is_none()) {
                warnings.push("rootIdentityUnknown");
            }
            if references.iter().any(|r| r.size != recorded_bytes) {
                warnings.push("conflictingRecordedSizes");
            }
            FilePlan {
                path,
                references,
                recorded_bytes,
                omitted_references,
                omitted_companions: omitted_companions.into_iter().collect(),
                only_known_catalog_path_for_people: only_known_catalog_path_for_people.into_iter().collect(),
                warnings,
            }
        })
        .collect();
    let recorded_path_bytes = files.iter().fold(0u64, |sum, f| sum.saturating_add(f.recorded_bytes));
    Ok(Draft { ids, files, non_file, revision: catalog.revision, recorded_path_bytes })
}

pub fn preview(s: &mut Session, ids: Option<BTreeSet<PhotoId>>) -> Result<Value> {
    let imports = ingest::archive_marks(s);
    let mut store = locked_store(s)?;
    preview_from(&mut store, &s.catalog, ids, &imports, s.library.as_ref().map(|l| l.journal().seq()))
}

pub(super) fn preview_from(
    store: &mut FsStore,
    catalog: &Catalog,
    ids: Option<BTreeSet<PhotoId>>,
    imports: &BTreeMap<u32, ingest::ArchiveMarks>,
    seq: Option<u64>,
) -> Result<Value> {
    let draft = plan(catalog, ids, imports)?;
    store.folder().check().map_err(|e| EngineError::Other(e.to_string()))?;
    store.create_folder(DIRECTORY).map_err(|e| EngineError::Other(e.to_string()))?;
    let at = store.dir().join(DIRECTORY);
    let info = std::fs::symlink_metadata(&at).map_err(|e| EngineError::Other(e.to_string()))?;
    if !info.is_dir() || info.file_type().is_symlink() {
        return Err(EngineError::Other("cleanup plan folder must be a real directory".into()));
    }
    let mut plans = FsStore::open(at).map_err(|e| EngineError::Other(e.to_string()))?;
    let id = token();
    let report = json!({"plan":id,"draft":draft,"catalogSequence":seq,"executable":false,"reclaimableBytes":null,"note":"Exact catalog path spellings, not physical file identity. No files moved and no catalog flags changed."});
    let bytes = serde_json::to_vec(&report).map_err(|e| EngineError::Other(e.to_string()))?;
    plans.write_new_with(&format!("{id}.json"), &mut |w| w.write_all(&bytes)).map_err(|e| EngineError::Other(e.to_string()))?;
    plans.sync().map_err(|e| EngineError::Other(e.to_string()))?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_catalog::{Op, Photo};
    #[test]
    fn cleanup_eligibility_is_exact_even_when_the_display_exposure_is_picked() {
        use lightcraft_catalog::MediaKind;
        let mut c = Catalog::new();
        let mut r = Photo::new(PhotoId(1), Source::File { path: "/fixture/pair.NEF".into() }, "pair.NEF", "NEF", 20, 20, "fixture");
        r.kind = MediaKind::Raw;
        r.flag = Flag::Reject;
        let mut j = Photo::new(PhotoId(2), Source::File { path: "/fixture/pair.JPG".into() }, "pair.JPG", "JPEG", 20, 20, "fixture");
        j.flag = Flag::Pick;
        c.apply(Op::Batch { ops: vec![Op::AddPhoto { photo: Box::new(r) }, Op::AddPhoto { photo: Box::new(j) }] }).unwrap();
        assert_eq!(c.exposure_flag(PhotoId(1)), Flag::Pick);
        assert_eq!(plan(&c, None, &BTreeMap::new()).unwrap().ids, BTreeSet::from([PhotoId(1)]));
        assert!(plan(&c, Some(BTreeSet::from([PhotoId(2)])), &BTreeMap::new()).is_err());
        assert_eq!(c.photo(PhotoId(1)).unwrap().flag, Flag::Reject);
        assert_eq!(c.photo(PhotoId(2)).unwrap().flag, Flag::Pick);
    }
    #[test]
    fn preview_does_not_expand_selected_records_or_ignore_shared_paths() {
        let mut c = Catalog::new();
        let mut p = Photo::new(PhotoId(1), Source::File { path: "/fixture/a.jpg".into() }, "a.jpg", "JPEG", 20, 20, "fixture");
        p.flag = Flag::Reject;
        p.file_size = 100;
        c.apply(Op::AddPhoto { photo: Box::new(p.clone()) }).unwrap();
        p.id = PhotoId(2);
        p.copy_of = Some(PhotoId(1));
        p.flag = Flag::Pick;
        p.rating = 4;
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        let draft = plan(&c, Some(BTreeSet::from([PhotoId(1)])), &BTreeMap::new()).unwrap();
        assert_eq!(draft.ids, BTreeSet::from([PhotoId(1)]));
        assert_eq!(draft.recorded_path_bytes, 100);
        assert_eq!(draft.files[0].omitted_references, vec![PhotoId(2)]);
        assert!(draft.files[0].warnings.contains(&"rated"));
        assert!(draft.files[0].warnings.contains(&"notAllReferencesRejected"));
        assert!(plan(&c, Some(BTreeSet::from([PhotoId(2)])), &BTreeMap::new()).is_err());
        assert_eq!(c.photo(PhotoId(1)).unwrap().flag, Flag::Reject);
        assert_eq!(c.photo(PhotoId(2)).unwrap().flag, Flag::Pick);
    }
}
