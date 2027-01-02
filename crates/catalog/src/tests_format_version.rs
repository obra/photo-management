//! Issue #102: catalog format versions. Older formats load and are upgraded; a newer format is
//! refused with a clear error and left untouched (never read in part, truncated or set aside).

use crate::journal::{LOG, SNAPSHOT, VERSION, encode_record};
use crate::*;

fn photo(c: &mut Catalog) -> Op {
    let id = c.alloc_photo_id();
    Op::AddPhoto { photo: Box::new(Photo::new(id, Source::File { path: format!("/p/{}.jpg", id.0) }, "p.jpg", "JPEG", 4, 3, "2026-01-01")) }
}

/// A catalog with two photos and the log line for a third op on top of it.
fn legacy_parts() -> (Catalog, String, Catalog) {
    let mut c = Catalog::new();
    for _ in 0..2 {
        let op = photo(&mut c);
        c.apply(op).unwrap();
    }
    let base = c.clone();
    let id = c.photos().next().unwrap().id;
    let op = Op::SetRating { id, rating: 4 };
    c.apply(op.clone()).unwrap();
    (base, format!("{}\n", encode_record(3, &op)), c)
}

fn snapshot_version(m: &MemStore) -> u64 {
    let v: serde_json::Value = serde_json::from_slice(&m.get(SNAPSHOT).unwrap()).unwrap();
    v["version"].as_u64().unwrap()
}

#[test]
fn v1_library_loads_and_is_upgraded() {
    let (base, log, full) = legacy_parts();
    let m = MemStore::new();
    m.set(SNAPSHOT, format!("{{\"format\":\"lightcraft-catalog\",\"version\":1,\"seq\":2,\"catalog\":{}}}\n", base.to_snapshot()).into_bytes());
    m.set(LOG, log.into_bytes());
    let (mut j, c, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert_eq!(c.to_snapshot(), full.to_snapshot());
    assert_eq!((r.replayed, r.upgraded_from), (1, Some(1)));
    // rewritten in this format before anything is appended
    assert_eq!(snapshot_version(&m), u64::from(VERSION));
    assert!(m.get(LOG).unwrap().is_empty());
    assert_eq!(j.seq(), 3);
    j.append(&[Op::SetLabelName { label: ColorLabel::ALL[0], name: Some("x".into()) }]).unwrap();
    drop(j);
    let (_, _, r) = Journal::open(Box::new(m)).unwrap();
    assert_eq!((r.replayed, r.upgraded_from), (1, None));
}

/// A library saved before albums could be ordered by hand opens as it was and is rewritten in the current format.
#[test]
fn v2_library_loads_and_is_upgraded() {
    let (base, log, full) = legacy_parts();
    let m = MemStore::new();
    m.set(SNAPSHOT, format!("{{\"format\":\"lightcraft-catalog\",\"version\":2,\"seq\":2,\"catalog\":{}}}\n", base.to_snapshot()).into_bytes());
    m.set(LOG, log.into_bytes());
    let (_, c, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert_eq!(c.to_snapshot(), full.to_snapshot());
    assert_eq!((r.replayed, r.upgraded_from), (1, Some(2)));
    assert_eq!(snapshot_version(&m), u64::from(VERSION));
}

/// A library saved before keywords could be listed on their own opens as it was and is rewritten
/// in the current format.
#[test]
fn v3_library_loads_and_is_upgraded() {
    let (base, log, full) = legacy_parts();
    let m = MemStore::new();
    m.set(SNAPSHOT, format!("{{\"format\":\"lightcraft-catalog\",\"version\":3,\"seq\":2,\"catalog\":{}}}\n", base.to_snapshot()).into_bytes());
    m.set(LOG, log.into_bytes());
    let (_, c, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert_eq!(c.to_snapshot(), full.to_snapshot());
    assert_eq!((r.replayed, r.upgraded_from), (1, Some(3)));
    assert_eq!(snapshot_version(&m), u64::from(VERSION));
}

/// A v6 library (before preview-only photos recorded which version decided it, #662) opens with
/// an empty stamp on its preview-only photos, so they are rechecked once, and is rewritten in the
/// current format.
#[test]
fn v6_preview_only_photo_loads_unstamped_and_is_upgraded() {
    let mut c = Catalog::new();
    let id = c.alloc_photo_id();
    let mut p = Photo::new(id, Source::File { path: "/p/a.cr3".into() }, "a.cr3", "CR3", 160, 120, "2026-01-01");
    p.kind = MediaKind::Raw;
    p.preview_only = Some("Cr3 files are not decoded yet".into());
    c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    let snap = c.to_snapshot();
    assert!(!snap.contains("preview_checked"), "an empty stamp isn't written");
    let m = MemStore::new();
    m.set(SNAPSHOT, format!("{{\"format\":\"lightcraft-catalog\",\"version\":6,\"seq\":1,\"catalog\":{snap}}}\n").into_bytes());
    let (_, loaded, r) = Journal::open(Box::new(m.clone())).unwrap();
    let p = loaded.photo(id).unwrap();
    assert_eq!(p.preview_only.as_deref(), Some("Cr3 files are not decoded yet"));
    assert_eq!(p.preview_checked, "");
    assert_eq!(r.upgraded_from, Some(6));
    assert_eq!(snapshot_version(&m), u64::from(VERSION));
}

#[test]
fn versionless_log_only_library_is_upgraded() {
    let mut c = Catalog::new();
    let op = photo(&mut c);
    c.apply(op.clone()).unwrap();
    let m = MemStore::new();
    m.set(LOG, format!("{}\n", encode_record(1, &op)).into_bytes());
    let (_, loaded, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert!(c.retire_lightroom_identity(), "log-only legacy owner has no source provenance");
    assert_eq!(loaded.to_snapshot(), c.to_snapshot());
    assert_eq!(r.upgraded_from, Some(0));
    assert_eq!(snapshot_version(&m), u64::from(VERSION));
}

/// A new library gets a snapshot in this format at once, so an older build never sees a bare log
/// it would read in part.
#[test]
fn new_library_is_written_in_this_format() {
    let m = MemStore::new();
    let (_, _, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert!(r.created);
    assert_eq!(r.upgraded_from, None);
    assert_eq!(snapshot_version(&m), u64::from(VERSION));
}

fn assert_refused_untouched(m: &MemStore) {
    let before = m.files.lock().unwrap().clone();
    let e = Journal::open(Box::new(m.clone())).err().expect("refused");
    assert!(matches!(e, CatalogError::Newer(_)), "{e:?}");
    let msg = e.to_string();
    assert!(msg.contains(concat!("newer version of ", lightcraft_product::name!())) && msg.contains("left unchanged"), "{msg}");
    assert_eq!(*m.files.lock().unwrap(), before, "nothing modified, nothing renamed");
}

#[test]
fn newer_snapshot_is_refused_untouched() {
    let (base, log, _) = legacy_parts();
    let m = MemStore::new();
    m.set(
        SNAPSHOT,
        format!("{{\"format\":\"lightcraft-catalog\",\"version\":{},\"seq\":2,\"catalog\":{}}}\n", VERSION + 1, base.to_snapshot()).into_bytes(),
    );
    m.set(LOG, log.into_bytes());
    assert_refused_untouched(&m);
    // even when its catalog doesn't parse as this version's
    let m = MemStore::new();
    m.set(
        SNAPSHOT,
        format!("{{\"format\":\"lightcraft-catalog\",\"version\":{},\"seq\":2,\"catalog\":{{\"photos\":7}}}}\n", VERSION + 1).into_bytes(),
    );
    assert_refused_untouched(&m);
    let e = Journal::open(Box::new(m)).err().unwrap().to_string();
    assert!(e.contains(&format!("v{}", VERSION + 1)), "{e}");
}

/// Issue #3962: `catalog.snap` at stamp `version` holding `base`, with `extra` spliced in as more
/// top-level members (empty: an ordinary snapshot).
fn snap_at(version: u32, base: &Catalog, extra: &str) -> Vec<u8> {
    format!("{{\"format\":\"lightcraft-catalog\",\"version\":{version},{extra}\"seq\":2,\"catalog\":{}}}\n", base.to_snapshot()).into_bytes()
}

/// The readable stamps the layout tests run at: this build's and an older one.
const READABLE: [u32; 3] = [VERSION, 1001, crate::journal::LIGHTCRAFT_VERSION];

/// A snapshot at a readable stamp with a top-level key this format never writes (a fork that kept
/// its photos elsewhere) is refused untouched, not loaded as a catalog without them and then saved
/// over by the upgrade or the next snapshot (#3962). Before the fix the open succeeded.
#[test]
fn unknown_top_level_key_is_refused_untouched() {
    let (base, log, _) = legacy_parts();
    for version in READABLE {
        for (key, extra) in [("segments", r#""segments":["0001.seg","0002.seg"],"#), ("photoIndex", r#""photoIndex":{"count":2},"#)] {
            let m = MemStore::new();
            m.set(SNAPSHOT, snap_at(version, &base, extra));
            m.set(LOG, log.clone().into_bytes());
            assert_refused_untouched(&m);
            let e = Journal::open(Box::new(m)).err().unwrap().to_string();
            assert!(e.contains(&format!("{key:?}")) && e.contains("layout isn't one this version reads"), "v{version}: {e}");
        }
    }
}

/// A `segments` folder next to an otherwise ordinary snapshot: the snapshot isn't the whole
/// library, so it is refused untouched (#3962). Also with no snapshot at all, where a new empty
/// one would otherwise be written beside the folder. Before the fix the open succeeded.
#[test]
fn segments_folder_is_refused_untouched() {
    let (base, log, _) = legacy_parts();
    for version in READABLE {
        let m = MemStore::new();
        m.set(SNAPSHOT, snap_at(version, &base, ""));
        m.set(LOG, log.clone().into_bytes());
        m.set("segments/0001.seg", b"photos live here".to_vec());
        assert_refused_untouched(&m);
        let e = Journal::open(Box::new(m)).err().unwrap().to_string();
        assert!(e.contains("\"segments\" folder") && e.contains("layout isn't one this version reads"), "v{version}: {e}");
    }
    // no snapshot, with and without a log: refused for the folder, and no catalog.snap or
    // catalog.log appears beside it
    for log in [None, Some(log)] {
        let m = MemStore::new();
        m.set("segments/0001.seg", b"photos live here".to_vec());
        if let Some(log) = &log {
            m.set(LOG, log.clone().into_bytes());
        }
        assert_refused_untouched(&m);
        let e = Journal::open(Box::new(m.clone())).err().unwrap().to_string();
        assert!(e.contains("\"segments\" folder") && e.contains("layout isn't one this version reads"), "log {}: {e}", log.is_some());
        assert_eq!(m.get(SNAPSHOT), None, "no snapshot written beside the folder");
        assert_eq!(m.get(LOG).is_some(), log.is_some(), "no log created");
    }
}

/// A store that can't tell whether a `segments` folder is there fails the open with that error,
/// before anything is written: guessing "no folder" would let the upgrade or a new snapshot save
/// over a library it couldn't see (#3962). With a snapshot and without one.
#[test]
fn a_folder_check_that_fails_stops_the_open_untouched() {
    let (base, log, _) = legacy_parts();
    for snap in [Some(snap_at(crate::journal::LIGHTCRAFT_VERSION, &base, "")), None] {
        let t = crate::tests_torn_append::Torn::default();
        if let Some(snap) = &snap {
            t.files.set(SNAPSHOT, snap.clone());
        }
        t.files.set(LOG, log.clone().into_bytes());
        t.folder_fails.store(true, std::sync::atomic::Ordering::SeqCst);
        let before = t.files.files.lock().unwrap().clone();
        let e = Journal::open(Box::new(t.clone())).err().expect("the open fails");
        assert!(matches!(&e, CatalogError::Io(m) if m.contains("folder listing refused")), "snapshot {}: {e:?}", snap.is_some());
        assert_eq!(*t.files.files.lock().unwrap(), before, "nothing written, nothing renamed");
        // the same store once it can answer: the library opens
        t.folder_fails.store(false, std::sync::atomic::Ordering::SeqCst);
        Journal::open(Box::new(t)).unwrap();
    }
}

/// A snapshot whose top level isn't an object is corrupt, not newer and not a catalog, and keeps
/// its bytes (#3962): an array, a string, a number or `null`, and an array that reads as the
/// stamp (`[format, version]`, which the header check takes) and so reaches the key check.
#[test]
fn non_object_snapshot_is_corrupt_and_untouched() {
    let stamp_array = format!("[\"lightcraft-catalog\",{VERSION}]\n");
    for top in ["[]", "\"lightcraft-catalog\"", "7", "null", stamp_array.as_str()] {
        let m = MemStore::new();
        m.set(SNAPSHOT, top.as_bytes().to_vec());
        let e = Journal::open(Box::new(m.clone())).err().expect("refused");
        assert!(matches!(&e, CatalogError::Corrupt(msg) if msg.starts_with(SNAPSHOT)), "{top:.20}: {e:?}");
        assert_eq!(m.get(SNAPSHOT).as_deref(), Some(top.as_bytes()), "{top:.20}: snapshot untouched");
        assert_eq!(m.get(LOG), None, "{top:.20}: no log created");
    }
}

/// The checks behind the one-pass read keep their order (#3989): a snapshot whose keys come in
/// another order than this build writes them, or whose catalog doesn't parse, still gets the
/// answer of stamp, then layout, then catalog — not the first problem the pass ran into.
#[test]
fn snapshot_checks_keep_their_order_off_the_one_pass_read() {
    let (base, log, full) = legacy_parts();
    let cat = base.to_snapshot();
    let open = |snap: String| {
        let m = MemStore::new();
        m.set(SNAPSHOT, snap.into_bytes());
        m.set(LOG, log.clone().into_bytes());
        (Journal::open(Box::new(m.clone())), m)
    };
    // the catalog first, the stamp last: still a readable library
    let (r, _) = open(format!("{{\"catalog\":{cat},\"seq\":2,\"version\":{VERSION},\"format\":\"lightcraft-catalog\"}}"));
    assert_eq!(r.unwrap().1.to_snapshot(), full.to_snapshot());
    // an unknown key after a catalog that doesn't parse: refused for the key, not corrupt
    let (r, m) = open(format!("{{\"format\":\"lightcraft-catalog\",\"version\":{VERSION},\"seq\":2,\"catalog\":{{\"photos\":7}},\"segments\":[]}}"));
    assert!(matches!(r.err(), Some(CatalogError::Newer(e)) if e.contains("\"segments\"")));
    assert_refused_untouched(&m);
    // a newer stamp after the catalog: refused for the version
    let (r, _) = open(format!("{{\"format\":\"lightcraft-catalog\",\"catalog\":{cat},\"seq\":2,\"version\":{}}}", VERSION + 1));
    assert!(matches!(r.err(), Some(CatalogError::Newer(e)) if e.contains(&format!("v{}", VERSION + 1))));
    // a key twice: corrupt, as the header check finds it
    let (r, _) = open(format!("{{\"format\":\"lightcraft-catalog\",\"version\":{VERSION},\"version\":{VERSION},\"seq\":2,\"catalog\":{cat}}}"));
    assert!(matches!(r.err(), Some(CatalogError::Corrupt(e)) if e.contains("duplicate field")));
}

/// The same refusal through the native store, where the folder is a real directory: the snapshot
/// and log keep their bytes and no file is added (#3962). Before the fix the open succeeded.
#[test]
fn segments_folder_on_disk_is_refused_untouched() {
    let (base, log, _) = legacy_parts();
    for version in READABLE {
        let dir = std::env::temp_dir().join(format!("lc-layout-{version}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("segments")).unwrap();
        std::fs::write(dir.join("segments").join("0001.seg"), b"photos live here").unwrap();
        let snap = snap_at(version, &base, "");
        std::fs::write(dir.join(SNAPSHOT), &snap).unwrap();
        std::fs::write(dir.join(LOG), log.as_bytes()).unwrap();
        let before = names(&dir);
        let e = Journal::open(Box::new(FsStore::open(&dir).unwrap())).err().expect("refused");
        assert!(matches!(e, CatalogError::Newer(_)), "{e:?}");
        assert_eq!(std::fs::read(dir.join(SNAPSHOT)).unwrap(), snap);
        assert_eq!(std::fs::read(dir.join(LOG)).unwrap(), log.as_bytes());
        assert_eq!(names(&dir), before, "no file added or renamed");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// The entries of `dir`, sorted (what an open may not add to or rename).
fn names(dir: &std::path::Path) -> Vec<std::ffi::OsString> {
    let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    v.sort();
    v
}

/// The native store's `has_folder` on disk (#3962): a regular file named `segments` is no folder
/// (the library opens), a `segments` folder with no snapshot beside it is refused and no
/// `catalog.snap` or `catalog.log` is created, and a link to a folder counts as the folder.
#[test]
fn segments_entries_on_disk() {
    let (base, log, full) = legacy_parts();
    let dir = std::env::temp_dir().join(format!("lc-layout-entries-{}", std::process::id()));

    // a file called `segments`: no folder, the library opens
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("segments"), b"not a folder").unwrap();
    std::fs::write(dir.join(SNAPSHOT), snap_at(VERSION, &base, "")).unwrap();
    std::fs::write(dir.join(LOG), log.as_bytes()).unwrap();
    let mut store = FsStore::open(&dir).unwrap();
    assert!(!store.has_folder("segments").unwrap());
    let (_, c, _) = Journal::open(Box::new(store)).unwrap();
    assert_eq!(c.to_snapshot(), full.to_snapshot());
    assert_eq!(std::fs::read(dir.join("segments")).unwrap(), b"not a folder");

    // a `segments` folder and nothing else: refused, nothing created beside it
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("segments")).unwrap();
    std::fs::write(dir.join("segments").join("0001.seg"), b"photos live here").unwrap();
    let before = names(&dir);
    let e = Journal::open(Box::new(FsStore::open(&dir).unwrap())).err().expect("refused");
    assert!(matches!(&e, CatalogError::Newer(m) if m.contains("\"segments\" folder")), "{e:?}");
    assert_eq!(names(&dir), before, "no catalog.snap or catalog.log created");

    // a link to a folder elsewhere: what another build would read, so refused too
    #[cfg(unix)]
    {
        let elsewhere = std::env::temp_dir().join(format!("lc-layout-elsewhere-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&elsewhere);
        std::fs::create_dir_all(&elsewhere).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join("segments")).unwrap();
        let snap = snap_at(VERSION, &base, "");
        std::fs::write(dir.join(SNAPSHOT), &snap).unwrap();
        let before = names(&dir);
        assert!(FsStore::open(&dir).unwrap().has_folder("segments").unwrap());
        let e = Journal::open(Box::new(FsStore::open(&dir).unwrap())).err().expect("refused");
        assert!(matches!(e, CatalogError::Newer(_)), "{e:?}");
        assert_eq!(std::fs::read(dir.join(SNAPSHOT)).unwrap(), snap);
        assert_eq!(names(&dir), before, "no file added or renamed");
        assert_eq!(names(&elsewhere), Vec::<std::ffi::OsString>::new(), "nothing written through the link");
        std::fs::remove_dir_all(&elsewhere).unwrap();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Controls for #3962: an ordinary library at a readable stamp still opens with its photos (a
/// `segments` *file* or a key-like string inside the catalog is no folder or top-level key), and a
/// stamp above [`VERSION`] is still refused for its version, even with an unknown key beside it.
#[test]
fn ordinary_layout_still_opens_and_a_newer_stamp_still_names_its_version() {
    let (base, log, full) = legacy_parts();
    for version in READABLE {
        let m = MemStore::new();
        m.set(SNAPSHOT, snap_at(version, &base, ""));
        m.set(LOG, log.clone().into_bytes());
        m.set("segments", b"not a folder".to_vec());
        let (_, c, r) = Journal::open(Box::new(m)).unwrap();
        assert_eq!(c.to_snapshot(), full.to_snapshot());
        assert_eq!(r.upgraded_from, (version != VERSION).then_some(version));
    }
    let m = MemStore::new();
    m.set(SNAPSHOT, snap_at(VERSION + 1, &base, r#""segments":[],"#));
    assert_refused_untouched(&m);
    let e = Journal::open(Box::new(m)).err().unwrap().to_string();
    assert!(e.contains(&format!("is catalog format v{}", VERSION + 1)), "{e}");
}

/// A log record with a valid CRC whose op this version doesn't know: refused, not taken for a
/// torn tail (truncated) or damage (renamed) — wherever it is in the log.
#[test]
fn unknown_op_in_the_log_is_refused_untouched() {
    let (base, log, _) = legacy_parts();
    let future = |seq: u64| {
        let body = r#"{"op":"fromTheFuture","id":1,"what":"something new"}"#;
        format!("{{\"seq\":{seq},\"crc\":{},\"op\":{body}}}\n", crc32fast::hash(body.as_bytes()))
    };
    let snap = format!("{{\"format\":\"lightcraft-catalog\",\"version\":{VERSION},\"seq\":2,\"catalog\":{}}}\n", base.to_snapshot());
    let id = base.photos().next().unwrap().id;
    let after = format!("{}\n", encode_record(5, &Op::SetRating { id, rating: 1 }));
    for log in [format!("{log}{}", future(4)), format!("{log}{}{after}", future(4)), format!("{}{log}", future(3))] {
        let m = MemStore::new();
        m.set(SNAPSHOT, snap.clone().into_bytes());
        m.set(LOG, log.into_bytes());
        assert_refused_untouched(&m);
    }
    // a known op with a field of an unknown shape is "newer" too
    let body = r#"{"op":"setRating","id":1,"rating":"five stars"}"#;
    let m = MemStore::new();
    m.set(SNAPSHOT, snap.into_bytes());
    m.set(LOG, format!("{log}{{\"seq\":4,\"crc\":{},\"op\":{body}}}\n", crc32fast::hash(body.as_bytes())).into_bytes());
    assert_refused_untouched(&m);
}

/// A CRC mismatch is still damage / a torn tail (not "newer").
#[test]
fn bad_crc_is_still_a_torn_tail() {
    let (base, log, _) = legacy_parts();
    let m = MemStore::new();
    m.set(
        SNAPSHOT,
        format!("{{\"format\":\"lightcraft-catalog\",\"version\":{VERSION},\"seq\":2,\"catalog\":{}}}\n", base.to_snapshot()).into_bytes(),
    );
    let body = r#"{"op":"fromTheFuture"}"#;
    m.set(LOG, format!("{log}{{\"seq\":4,\"crc\":1,\"op\":{body}}}\n").into_bytes());
    let (_, _, r) = Journal::open(Box::new(m)).unwrap();
    assert!(r.torn_bytes > 0 && r.damaged.is_none(), "{r:?}");
}

/// A v13 library (bursts as culling made them) reads every analysis as not arranged by hand and
/// is rewritten in the current format; a place set by hand survives the round trip, and none is
/// written for a photo left as culling placed it.
#[test]
fn v13_analysis_loads_unarranged_and_is_upgraded() {
    let mut c = Catalog::new();
    let id = c.alloc_photo_id();
    let mut p = Photo::new(id, Source::File { path: "/p/a.jpg".into() }, "a.jpg", "JPEG", 160, 120, "2026-01-01");
    p.analysis = Some(Analysis { sharpness: 61.0, clipped: 0.01, group: Some(2), best: true, ..Default::default() });
    c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    let snap = c.to_snapshot();
    assert!(!snap.contains("rank"), "nothing new is written for a burst culling made: {snap}");
    let m = MemStore::new();
    m.set(SNAPSHOT, format!("{{\"format\":\"lightcraft-catalog\",\"version\":13,\"seq\":1,\"catalog\":{snap}}}\n").into_bytes());
    let (_, loaded, r) = Journal::open(Box::new(m.clone())).unwrap();
    let a = loaded.photo(id).unwrap().analysis.unwrap();
    assert_eq!((a.group, a.best, a.rank, a.by_hand()), (Some(2), true, None, false));
    assert_eq!(r.upgraded_from, Some(13));
    assert_eq!(snapshot_version(&m), u64::from(VERSION));
    // a place set by hand round-trips
    let mut c = loaded;
    let b = Analysis { rank: Some(1), best: false, ..a };
    c.apply(Op::SetAnalysis { id, analysis: Some(b) }).unwrap();
    let again: Catalog = serde_json::from_str(&c.to_snapshot()).unwrap();
    assert_eq!(again.photo(id).unwrap().analysis, Some(b));
}

#[test]
fn v14_denoiser_is_pinned_during_upgrade_and_only_once() {
    let mut base = Catalog::new();
    let id = base.alloc_photo_id();
    let mut local = Photo::new(id, Source::File { path: "/p/a.dng".into() }, "a.dng", "DNG", 160, 120, "2026-01-01");
    local.local = true;
    Arc::make_mut(&mut local.develop).enhance.denoise = 25.0;
    Arc::make_mut(&mut local.develop).enhance.denoise_on = Some(false);
    local.import_look = Some(local.develop.clone());
    local.set_local_baseline();
    base.apply(Op::AddPhoto { photo: Box::new(local) }).unwrap();

    let id2 = base.alloc_photo_id();
    let mut other = Photo::new(id2, Source::File { path: "/p/b.dng".into() }, "b.dng", "DNG", 160, 120, "2026-01-01");
    let legacy_pin = DenoiseModelPin { id: "legacy".into(), version: "1".into(), sha256: Some("a".repeat(64)) };
    let existing_pin = DenoiseModelPin { id: "existing".into(), version: "2".into(), sha256: None };
    let mut pinned = DevelopSettings::default();
    pinned.enhance.denoise = 40.0;
    pinned.enhance.denoise_model = Some(existing_pin.clone());
    other.versions.push(Version { name: "Saved".into(), created: "then".into(), settings: Arc::new(pinned), auto: false });
    let unedited = other.develop.clone();
    base.apply(Op::AddPhoto { photo: Box::new(other) }).unwrap();

    let mut step = DevelopSettings::default();
    step.enhance.denoise_on = Some(true);
    let op = Op::PushHistory { id: id2, step: HistoryStep { label: "Denoise".into(), settings: Arc::new(step), start: false } };
    let m = MemStore::new();
    let old = format!("{{\"format\":\"lightcraft-catalog\",\"version\":14,\"seq\":2,\"catalog\":{}}}\n", base.to_snapshot()).into_bytes();
    m.set(SNAPSHOT, old.clone());
    let log = format!("{}\n", encode_record(3, &op)).into_bytes();
    m.set(LOG, log.clone());

    assert!(matches!(Journal::open(Box::new(m.clone())), Err(CatalogError::Invalid(why)) if why.contains("previous denoise model")));
    assert_eq!(m.get(SNAPSHOT), Some(old.clone()));
    assert_eq!(m.get(LOG), Some(log.clone()));
    let err = CatalogError::Io("cannot preserve the global model".into());
    assert_eq!(
        Journal::open_with_legacy_denoise(Box::new(m.clone()), || Err(CatalogError::Io("cannot preserve the global model".into()))).err(),
        Some(err)
    );
    assert_eq!(m.get(SNAPSHOT), Some(old.clone()));
    assert_eq!(m.get(LOG), Some(log));

    let (_, loaded, report) = Journal::open_with_legacy_denoise(Box::new(m.clone()), || Ok(legacy_pin.clone())).unwrap();
    assert_eq!((report.replayed, report.upgraded_from), (1, Some(14)));
    assert_eq!(m.get(&report.kept[0]), Some(old));
    let first = loaded.photo(id).unwrap();
    assert!(first.untouched_local());
    assert_eq!(first.develop.enhance.denoise_on, Some(false));
    assert_eq!(first.develop.enhance.denoise_model.as_ref(), Some(&legacy_pin));
    assert_eq!(first.import_look.as_ref().unwrap().enhance.denoise_model.as_ref(), Some(&legacy_pin));
    let second = loaded.photo(id2).unwrap();
    assert_eq!(second.develop, unedited);
    assert_eq!(second.history[0].settings.enhance.denoise_model.as_ref(), Some(&legacy_pin));
    assert_eq!(second.versions[0].settings.enhance.denoise_model.as_ref(), Some(&existing_pin));

    let snapshot = m.get(SNAPSHOT);
    let (_, reopened, report) = Journal::open_with_legacy_denoise(Box::new(m.clone()), || panic!("already migrated")).unwrap();
    assert_eq!(report.upgraded_from, None);
    assert_eq!(reopened.to_snapshot(), loaded.to_snapshot());
    assert_eq!(m.get(SNAPSHOT), snapshot);
}

#[test]
fn pinned_ops_protect_a_library_until_its_current_snapshot_is_durable() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static FULL: AtomicBool = AtomicBool::new(true);
    for old_library in [true, false] {
        FULL.store(true, Ordering::SeqCst);
        let files = MemStore::new();
        let (base, old_log, _) = legacy_parts();
        let old_snap = format!("{{\"format\":\"lightcraft-catalog\",\"version\":14,\"seq\":2,\"catalog\":{}}}\n", base.to_snapshot());
        if old_library {
            files.set(SNAPSHOT, old_snap.as_bytes().to_vec());
            files.set(LOG, old_log.as_bytes().to_vec());
        }
        let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT && FULL.load(Ordering::SeqCst) };
        let (mut journal, mut catalog, report) = Journal::open(Box::new(store)).unwrap();
        assert_eq!(report.upgraded_from, None);
        let seq = journal.seq();
        let add = photo(&mut catalog);
        catalog.apply(add.clone()).unwrap();
        let id = catalog.photos().next().unwrap().id;
        let rating = Op::SetRating { id, rating: 1 };
        let mut develop = DevelopSettings::default();
        develop.enhance.denoise_model = Some(DenoiseModelPin { id: "custom".into(), version: "2".into(), sha256: Some("a".repeat(64)) });
        let develop = Arc::new(develop);
        let pinned = Op::Batch { ops: vec![Op::SetDevelop { id, settings: develop.clone(), label: "Model".into(), edited: None }] };
        catalog.apply(rating.clone()).unwrap();
        catalog.apply(pinned.clone()).unwrap();
        journal.append(&[add, rating.clone(), pinned.clone()]).unwrap();
        let log = String::from_utf8(files.get(LOG).unwrap()).unwrap();
        let mut tail = log.lines().rev();
        let protected = tail.next().unwrap();
        assert_eq!(tail.next().unwrap(), encode_record(seq + 2, &rating), "an ordinary edit stays readable");
        assert_eq!(journal::decode_record(protected), Some((seq + 3, pinned.clone())));
        // The v14 reader verifies the CRC, then deserializes the body directly as Op.
        // A valid CRC with an unknown op is Newer, which refuses the library untouched.
        let record: serde_json::Value = serde_json::from_str(protected).unwrap();
        let body = protected.split_once(",\"op\":").unwrap().1.strip_suffix('}').unwrap();
        assert_eq!(record["crc"].as_u64(), Some(u64::from(crc32fast::hash(body.as_bytes()))));
        assert!(serde_json::from_str::<Op>(body).is_err());

        // Reopening after a crash replays the tagged change from the log.
        let crashed = MemStore::new();
        if old_library {
            crashed.set(SNAPSHOT, old_snap.as_bytes().to_vec());
        }
        crashed.set(LOG, log.into_bytes());
        let (_, reopened, _) = Journal::open(Box::new(crashed)).unwrap();
        assert_eq!(reopened.photo(id).unwrap().develop, develop);

        FULL.store(false, Ordering::SeqCst);
        journal.snapshot(&catalog).unwrap();
        if old_library {
            assert_eq!(files.get("catalog.snap.v14-3"), Some(old_snap.into_bytes()));
            assert_eq!(files.get("catalog.log.v14-3"), Some(old_log.into_bytes()));
        }
        journal.append(std::slice::from_ref(&pinned)).unwrap();
        assert_eq!(String::from_utf8(files.get(LOG).unwrap()).unwrap(), encode_record(seq + 4, &pinned) + "\n");
    }
}

#[test]
fn an_album_with_a_custom_order_is_protected_while_the_library_is_in_its_old_format() {
    let files = MemStore::new();
    let (base, old_log, _) = legacy_parts();
    let old_snap = format!("{{\"format\":\"lightcraft-catalog\",\"version\":25,\"seq\":2,\"catalog\":{}}}\n", base.to_snapshot());
    files.set(SNAPSHOT, old_snap.into_bytes());
    files.set(LOG, old_log.into_bytes());
    let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, mut catalog, _) = Journal::open(Box::new(store)).unwrap();
    let seq = journal.seq();
    let ids: Vec<PhotoId> = catalog.photos().map(|p| p.id).collect();
    let (plain_id, ordered_id) = (catalog.alloc_album_id(), catalog.alloc_album_id());
    let plain = Op::AddAlbum { album: Album { photos: ids.clone(), ..Album::new(plain_id, "Plain") } };
    let ordered = Op::AddAlbum { album: Album { photos: ids.clone(), photo_order: vec![ids[1], ids[0]], ..Album::new(ordered_id, "Ordered") } };
    let batch = Op::Batch { ops: vec![ordered.clone()] };
    catalog.apply(plain.clone()).unwrap();
    catalog.apply(ordered.clone()).unwrap();
    journal.append(&[plain.clone(), ordered.clone(), batch.clone()]).unwrap();
    let log = String::from_utf8(files.get(LOG).unwrap()).unwrap();
    let mut tail = log.lines().rev();
    let (protected_batch, protected_album) = (tail.next().unwrap(), tail.next().unwrap());
    assert_eq!(tail.next().unwrap(), encode_record(seq + 1, &plain), "an album without an order stays readable");
    for (line, op) in [(protected_album, &ordered), (protected_batch, &batch)] {
        assert_eq!(journal::decode_record(line).map(|(_, op)| op), Some(op.clone()));
        let body = line.split_once(",\"op\":").unwrap().1.strip_suffix('}').unwrap();
        assert!(serde_json::from_str::<Op>(body).is_err(), "an older build refuses it");
        // what a format-25 build knows: a plain op, or the denoiser or Import-step tag around one
        #[derive(serde::Deserialize)]
        #[serde(tag = "op", rename_all = "camelCase")]
        enum Format25 {
            PinnedDenoise { change: Op },
            StartStep { change: Op },
        }
        let format25 = serde_json::from_str(body).map(|(Format25::PinnedDenoise { change } | Format25::StartStep { change })| change);
        assert!(format25.is_err(), "a format-25 build refuses it too");
    }
}

/// Both automatic and hand-picked profiles used five gain coefficients before v20. A library whose upgrade
/// is deferred must not journal measured attenuation, which an older reader would refuse the whole library for;
/// it is journaled once a snapshot has upgraded the library.
#[test]
fn vignette_gain_loads_and_attenuation_waits_for_the_upgrade() {
    use lightcraft_develop::LensSource;
    use serde_json::json;
    for (version, source) in [(16_u32, LensSource::Database), (17, LensSource::Chosen), (18, LensSource::Chosen), (19, LensSource::Chosen)] {
        let (base, _, _) = legacy_parts();
        let id = base.photos().next().unwrap().id;
        let key = id.0.to_string();
        let mut snap = json!({"format":"lightcraft-catalog", "version":version, "seq":2, "catalog":base});
        let gain = json!([0.5, 0.0, 0.0, 0.0, 0.0]);
        let mut lens = json!({"vignette":{"k":gain, "center":{"x":0.5, "y":0.5}, "radius":0.6}, "source":source});
        snap["catalog"]["photos"][&key]["embedded_lens"] = lens.clone();
        let files = MemStore::new();
        files.set(SNAPSHOT, serde_json::to_vec(&snap).unwrap());

        let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
        let (mut journal, catalog, report) = Journal::open(Box::new(store)).unwrap();
        assert_eq!(report.upgraded_from, None);
        assert_eq!(snapshot_version(&files), u64::from(version));
        let loaded = catalog.photo(id).unwrap().embedded_lens.as_deref().unwrap();
        assert!(loaded.vignette.unwrap().gain_at_radius_squared(1.0) > 1.0);
        assert_eq!(serde_json::to_value(loaded).unwrap()["vignette"]["k"], gain);

        lens["vignette"]["k"] = json!({"attenuation":[-0.8, -0.3, 0.05]});
        let boxed: Box<lightcraft_develop::EmbeddedLens> = serde_json::from_value(lens).unwrap();
        let change = Op::SetEmbeddedLens { id, lens: Some(boxed.clone()) };
        let batch = Op::Batch { ops: vec![change.clone()] };
        let mut added = (**catalog.photo(id).unwrap()).clone();
        added.embedded_lens = Some(boxed);
        let add = Op::AddPhoto { photo: Box::new(added) };
        for op in [&change, &batch, &add] {
            assert!(journal.needs_snapshot_for(std::slice::from_ref(op)), "v{version}: attenuation needs the upgrade first");
            assert!(journal.append(std::slice::from_ref(op)).is_err());
            assert!(files.get(LOG).is_none_or(|log| log.is_empty()), "v{version}: nothing reached the log");
        }
        let rating = Op::SetRating { id, rating: 4 };
        assert!(!journal.needs_snapshot_for(std::slice::from_ref(&rating)));
        journal.append(std::slice::from_ref(&rating)).unwrap();
        drop(journal);

        // the plain store upgrades the library; then the attenuation is journaled and replays
        let (mut journal, _, report) = Journal::open(Box::new(files.clone())).unwrap();
        assert_eq!((report.upgraded_from, report.replayed), (Some(version), 1));
        assert_eq!(snapshot_version(&files), u64::from(VERSION));
        assert!(!journal.needs_snapshot_for(std::slice::from_ref(&change)));
        journal.append(std::slice::from_ref(&change)).unwrap();
        drop(journal);
        let log = String::from_utf8(files.get(LOG).unwrap()).unwrap();
        let last = log.lines().last().unwrap();
        assert_eq!(journal::decode_record(last), Some((4, change)));
        let record: serde_json::Value = serde_json::from_str(last).unwrap();
        let k = &record["op"]["lens"]["vignette"]["k"];
        assert_eq!(k, &json!({"attenuation":[-0.8, -0.3, 0.05]}));
        assert!(serde_json::from_value::<[f64; 5]>(k.clone()).is_err(), "older readers must reject the new coefficient shape");

        let (_, replayed, report) = Journal::open(Box::new(files.clone())).unwrap();
        assert_eq!((report.upgraded_from, report.replayed), (None, 1));
        let restored = replayed.photo(id).unwrap().embedded_lens.as_deref().unwrap();
        assert_eq!(restored.source, source);
        assert_eq!(restored.vignette.unwrap().gain_at_radius_squared(1.0), lightcraft_develop::EmbeddedVignette::MIN_ATTENUATION.recip());
        let (_, reopened, _) = Journal::open(Box::new(files)).unwrap();
        assert_eq!(reopened.photo(id).unwrap().embedded_lens.as_deref(), Some(restored));
    }
}

/// Both v18 and v19 readers already understand source facts. A deferred upgrade for lens shading
/// must not prevent Reload from saving the white balance it read from the file.
#[test]
fn v18_and_v19_can_still_journal_source_facts_during_a_deferred_lens_upgrade() {
    for version in [18, 19] {
        let (base, _, _) = legacy_parts();
        let id = base.photos().next().unwrap().id;
        let files = MemStore::new();
        files.set(SNAPSHOT, snap_at(version, &base, ""));
        let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
        let (mut journal, _, _) = Journal::open(Box::new(store)).unwrap();
        journal.append(&[Op::SetSourceWb { id, wb: Some((5200.0, 3.0)), relative: Some(true) }]).unwrap();
        drop(journal);
        let (_, catalog, report) = Journal::open(Box::new(files)).unwrap();
        assert_eq!((report.upgraded_from, report.replayed), (Some(version), 1));
        let photo = catalog.photo(id).unwrap();
        assert_eq!(photo.as_shot_wb, Some((5200.0, 3.0)));
        assert_eq!(photo.source_relative_wb, Some(true));
    }
}

/// A blocked snapshot upgrade must leave earlier features writable. Check the
/// next format as well so a newly added field cannot borrow its predecessor's stamp.
#[test]
fn deferred_upgrades_only_block_changes_the_snapshot_cannot_replay() {
    for version in 19..=29 {
        let (base, _, _) = legacy_parts();
        let id = base.photos().next().unwrap().id;
        let files = MemStore::new();
        files.set(SNAPSHOT, snap_at(version, &base, ""));
        let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
        let (mut journal, mut catalog, _) = Journal::open(Box::new(store)).unwrap();
        let mut check = |op, allowed| {
            let batch = Op::Batch { ops: vec![op] };
            let before = files.get(LOG);
            assert_eq!(journal.append(&[batch]).is_ok(), allowed, "format {version}");
            assert_eq!(files.get(LOG) != before, allowed, "format {version}");
        };
        let lens = serde_json::from_value(serde_json::json!({
            "vignette": {"k": {"attenuation": [-0.8, -0.3, 0.05]}, "center": {"x":0.5,"y":0.5}, "radius":0.6},
            "source": lightcraft_develop::LensSource::Chosen
        }))
        .unwrap();
        check(Op::SetEmbeddedLens { id, lens: Some(lens) }, version >= 20);
        let mut album = Album::new(catalog.alloc_album_id(), "Without a caption");
        album.smart = Some(Box::new(Filter { missing: Some("caption".into()), ..Default::default() }));
        check(Op::AddAlbum { album }, version >= 21);
        // A catalog with recipe support can still be too old for a JPEG-only album.
        let mut meta = catalog.photo(id).unwrap().meta.clone();
        meta.fuji_recipe_known = true;
        check(Op::SetMeta { id, meta: Box::new(meta) }, version >= 28);
        let mut jpeg = Album::new(catalog.alloc_album_id(), "JPEG");
        jpeg.smart = Some(Box::new(Filter { jpeg_only: true, ..Default::default() }));
        check(Op::AddAlbum { album: jpeg }, version >= 29);

        check(Op::SetRating { id, rating: 4 }, true);
    }
}

/// A reader through v22 would lose the raw alias on Add or refuse to replay a legacy DNG repair.
#[test]
fn dng_origins_wait_for_the_snapshot_upgrade_and_replay_together() {
    let (base, _, _) = legacy_parts();
    let mut added = (**base.photos().next().unwrap()).clone();
    let id = added.id;
    added.dng_origin = Some(Box::new(("raw".into(), "dng".into())));
    let change = Op::SetDngOrigin { id, origin: added.dng_origin.clone() };
    for version in [20, 21, 22] {
        let files = MemStore::new();
        files.set(SNAPSHOT, snap_at(version, &base, ""));
        let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
        let (mut journal, _, _) = Journal::open(Box::new(store)).unwrap();
        assert!(journal.append(&[Op::AddPhoto { photo: Box::new(added.clone()) }]).is_err());
        assert!(journal.append(&[Op::Batch { ops: vec![change.clone()] }]).is_err());
        journal.append(&[Op::SetRating { id, rating: 4 }]).unwrap();
        drop(journal);

        let (mut journal, _, report) = Journal::open(Box::new(files.clone())).unwrap();
        assert_eq!((report.upgraded_from, report.replayed), (Some(version), 1));
        journal.append(std::slice::from_ref(&change)).unwrap();
        drop(journal);
        let (_, catalog, _) = Journal::open(Box::new(files)).unwrap();
        assert_eq!(catalog.photo(id).unwrap().dng_origin.as_deref(), Some(&("raw".into(), "dng".into())));
    }
}

/// Guard for the version rule (see `journal` → *Format versions*): adding an [`Op`] variant breaks
/// this match. When it does, bump `journal::VERSION`, add a row to the format table, and add the
/// variant here under the new version. A version that only adds serialized fields raises
/// `NEWEST_FIELDS` instead.
#[test]
fn op_variants_are_versioned() {
    fn since(op: &Op) -> u32 {
        match op {
            Op::AddPhoto { .. }
            | Op::RemovePhoto { .. }
            | Op::SetRating { .. }
            | Op::SetFlag { .. }
            | Op::SetLabel { .. }
            | Op::SetDevelop { .. }
            | Op::SetMeta { .. }
            | Op::SetDeleted { .. }
            | Op::SetLocal { .. }
            | Op::SetVersions { .. }
            | Op::SetHistory { .. }
            | Op::PushHistory { .. }
            | Op::AddAlbum { .. }
            | Op::RemoveAlbum { .. }
            | Op::RenameAlbum { .. }
            | Op::MoveAlbum { .. }
            | Op::SetAlbumPhotos { .. }
            | Op::SetAlbumCover { .. }
            | Op::SetAlbumRules { .. }
            | Op::AddStack { .. }
            | Op::RemoveStack { .. }
            | Op::SetStack { .. }
            | Op::SetCaptured { .. }
            | Op::SetAnalysis { .. }
            | Op::SetFile { .. }
            | Op::Relink { .. }
            | Op::SetContent { .. }
            | Op::SetLabelName { .. }
            | Op::Batch { .. } => 1,
            Op::SetBrowsed { .. } => 2,
            Op::SetAlbumOrder { .. } => 3,
            Op::SetEmbeddedLens { .. } => 4,
            Op::SetKeyword { .. } => 5,
            Op::SetFolderRecord { .. } => 6,
            Op::SetAsShotWb { .. } => 7,
            Op::SetHistoryCursor { .. } => 8,
            Op::SetLensChecked { .. } => 16,
            Op::SetSourceWb { .. } => 18,
            Op::SetDngOrigin { .. } => 27,
            Op::SetSidecarReadProfile { .. } => 23,
            Op::SetAlbumPhotoOrder { .. } => 26,
            Op::SetStopHint { .. } | Op::SetFileFacts { .. } | Op::ChangeAlbumPhotos { .. } | Op::SetLibrarySettings { .. } => 1001,
            Op::SetXmpIntent { .. } => 1003,
            Op::SetCaptureProvenance { .. } => 1005,
            Op::SetCullReceipt { .. } => 1006,
            Op::AdoptEmptyLightroomIndex | Op::LightroomIdentityDelta { .. } => 1008,
        }
    }
    /// v1001: `Photo.modified`, `quick_hash`, `ingest` and `stop_hint`, and `Catalog.settings`; v30: `DevelopSettings.infrared`.
    /// v29: `Filter.jpeg_only`.
    /// v28: `Meta.fuji_recipe`, `Meta.fuji_recipe_known` and `Meta.fuji_recipe_recheck`.
    /// v27: `Photo.dng_origin`.
    /// v26: `Album.photo_order`; v25: `Meta.film_stock`, `film_camera` and `film_lens`.
    /// v24: the `Negative` toning controls; v23: `Photo.sidecar_read_profile`; v22: `HistoryStep.start`;
    /// v21 adds `Filter.missing` to saved smart albums;
    /// v20: `EmbeddedVignette.k` attenuation; v19: `Negative.measure_border`;
    /// v18: `Op::Relink.kind` and `Photo.source_relative_wb`; v17: `EmbeddedLens.source = chosen`.
    /// Earlier fields include the lens lookup stamp (v16), denoiser choice (v15), rank (v14) and Lens Blur (v13).
    const NEWEST_FIELDS: u32 = 1008;
    let newest = since(&Op::AdoptEmptyLightroomIndex);
    assert_eq!(newest.max(NEWEST_FIELDS), VERSION, "the newest op's or fields' version must be the current format version");
}

/// A v27 reader silently drops recipe metadata. Require the new snapshot before writing it, including known absence.
#[test]
fn fuji_recipes_wait_for_the_snapshot_upgrade_and_replay() {
    let (base, _, _) = legacy_parts();
    let id = base.photos().next().unwrap().id;
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(27, &base, ""));
    let blocked = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, mut catalog, report) = Journal::open(Box::new(blocked)).unwrap();
    assert!(report.upgraded_from.is_none());
    let mut meta = catalog.photo(id).unwrap().meta.clone();
    assert!(!meta.fuji_recipe_known && meta.fuji_recipe.is_none());
    meta.film_stock = "Portra 400".into();
    journal.append(&[Op::SetMeta { id, meta: Box::new(meta.clone()) }]).unwrap();

    let recipe = lightcraft_meta::FujiRecipe {
        rows: vec![lightcraft_meta::FujiRow { tag: 0x1401, label: "Film simulation".into(), value: "Classic Chrome".into() }],
    };
    meta.fuji_recipe = Some(recipe);
    let update = Op::SetMeta { id, meta: Box::new(meta.clone()) };
    let added_id = catalog.alloc_photo_id();
    let mut added = Photo::new(added_id, Source::File { path: "/p/new.jpg".into() }, "new.jpg", "JPEG", 4, 3, "2026-01-01");
    added.meta.fuji_recipe_known = true;
    let import = Op::Batch { ops: vec![Op::AddPhoto { photo: Box::new(added) }] };
    let before = files.get(LOG);
    for op in [&update, &import] {
        assert!(journal.append(std::slice::from_ref(op)).is_err());
    }
    assert_eq!(files.get(LOG), before);
    drop(journal);

    let (mut journal, _, report) = Journal::open(Box::new(files.clone())).unwrap();
    assert_eq!((report.upgraded_from, report.replayed), (Some(27), 1));
    journal.append(&[update, import]).unwrap();
    drop(journal);
    let (_, reopened, report) = Journal::open(Box::new(files)).unwrap();
    assert_eq!((report.upgraded_from, report.replayed), (None, 2));
    assert_eq!(reopened.photo(id).unwrap().meta, meta);
    let absent = &reopened.photo(added_id).unwrap().meta;
    assert!(absent.fuji_recipe_known && absent.fuji_recipe.is_none());
}

#[test]
fn infrared_edits_wait_for_a_durable_upgrade() {
    let (base, log, _) = legacy_parts();
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(28, &base, ""));
    files.set(LOG, log.into_bytes());
    let blocked = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, mut catalog, report) = Journal::open(Box::new(blocked)).unwrap();
    assert_eq!(report.upgraded_from, None);

    let photo = catalog.photos().next().unwrap();
    let id = photo.id;
    let mut meta = photo.meta.clone();
    meta.fuji_recipe_known = true;
    let settings = Arc::new(DevelopSettings { infrared: true, ..(*photo.develop).clone() });
    let op = Op::Batch { ops: vec![Op::SetDevelop { id, settings, label: "Infrared".into(), edited: None }] };
    let before = files.get(LOG);
    assert!(journal.needs_snapshot_for(std::slice::from_ref(&op)));
    assert!(journal.append(std::slice::from_ref(&op)).is_err());
    assert_eq!(files.get(LOG), before);
    let compatible = Op::SetRating { id, rating: 5 };
    catalog.apply(compatible.clone()).unwrap();
    journal.append(&[compatible]).unwrap();
    let mut recipe = [Op::SetMeta { id, meta: Box::new(meta.clone()) }];
    journal.omit_deferred_recipes(&mut recipe);
    journal.append(&recipe).unwrap();
    drop(journal);

    let (mut journal, mut catalog, report) = Journal::open(Box::new(files.clone())).unwrap();
    assert_eq!(report.upgraded_from, Some(28));
    assert_eq!(snapshot_version(&files), u64::from(VERSION));
    catalog.apply(op.clone()).unwrap();
    journal.append(&[op]).unwrap();
    drop(journal);
    let (_, reopened, _) = Journal::open(Box::new(files)).unwrap();
    let photo = reopened.photo(id).unwrap();
    assert!(photo.develop.infrared);
    assert_eq!(photo.rating, 5);
    assert_eq!(photo.meta, meta);
}

#[test]
fn older_catalogs_already_carrying_infrared_require_an_upgrade() {
    let (base, _, _) = legacy_parts();
    let id = base.photos().next().unwrap().id;
    let settings = Arc::new(DevelopSettings { infrared: true, ..DevelopSettings::default() });
    let step = HistoryStep { label: "Infrared".into(), settings, start: false };
    let op = Op::Batch { ops: vec![Op::PushHistory { id, step }] };
    let mut edited = base.clone();
    edited.apply(op.clone()).unwrap();

    for version in [27, 28, 29] {
        for (snapshot, log) in
            [(snap_at(version, &base, ""), format!("{}\n", encode_record(3, &op)).into_bytes()), (snap_at(version, &edited, ""), vec![])]
        {
            let files = MemStore::new();
            files.set(SNAPSHOT, snapshot.clone());
            files.set(LOG, log.clone());
            let blocked = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
            let error = Journal::open(Box::new(blocked)).err().expect("infrared settings require the upgrade");
            assert!(matches!(error, CatalogError::Io(message) if message.contains("can't be upgraded")));
            assert_eq!((files.get(SNAPSHOT), files.get(LOG)), (Some(snapshot), Some(log)));

            let (_, catalog, report) = Journal::open(Box::new(files.clone())).unwrap();
            assert_eq!(report.upgraded_from, Some(version));
            assert!(catalog.photo(id).unwrap().history.last().unwrap().settings.infrared);
            let (_, reopened, _) = Journal::open(Box::new(files)).unwrap();
            assert!(reopened.photo(id).unwrap().history.last().unwrap().settings.infrared);
        }
    }
}

#[test]
fn v15_relink_replays_without_kind_and_new_classification_has_an_exact_inverse() {
    let mut c = Catalog::new();
    let id = c.alloc_photo_id();
    let mut p = Photo::new(id, Source::File { path: "/old.dng".into() }, "old.dng", "DNG", 4, 3, "");
    p.kind = MediaKind::Raw;
    Arc::make_mut(&mut p.develop).enhance.denoise = 25.0;
    c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    let legacy: Op = serde_json::from_value(serde_json::json!({
        "op": "relink", "id": id.0, "file_name": "moved.dng",
        "source": {"type": "file", "path": "/moved.dng"}, "format": "DNG"
    }))
    .unwrap();
    let record = encode_record(1, &legacy);
    assert!(!record.contains("\"kind\""), "old path-only records omit classification");
    let store = MemStore::new();
    store.set(SNAPSHOT, format!("{{\"format\":\"lightcraft-catalog\",\"version\":15,\"seq\":0,\"catalog\":{}}}\n", c.to_snapshot()).into_bytes());
    store.set(LOG, format!("{record}\n").into_bytes());
    let (mut journal, mut c, report) = Journal::open(Box::new(store.clone())).unwrap();
    assert_eq!((report.replayed, report.upgraded_from), (1, Some(15)));
    assert_eq!(snapshot_version(&store), u64::from(VERSION));
    assert_eq!(c.photo(id).unwrap().file_name, "moved.dng");
    assert_eq!(c.photo(id).unwrap().source, Source::File { path: "/moved.dng".into() });
    let before = c.photo(id).unwrap().clone();
    assert_eq!(before.kind, MediaKind::Raw);
    assert!(before.develop.enhance.denoise_model.is_none(), "upgrading v15 must not pin the legacy v14 denoiser");
    let updated = Op::Relink {
        id,
        file_name: "image.png".into(),
        source: Source::File { path: "/image.png".into() },
        format: Some("PNG".into()),
        kind: Some(MediaKind::Image),
    };
    let inverse = c.apply(updated.clone()).unwrap();
    assert_eq!((c.photo(id).unwrap().kind, c.photo(id).unwrap().format.as_str()), (MediaKind::Image, "PNG"));
    assert!(matches!(&inverse, Op::Relink { kind: Some(MediaKind::Raw), format: Some(format), .. } if format == "DNG"));
    c.apply(inverse).unwrap();
    assert_eq!(c.photo(id).unwrap(), &before);
    c.apply(updated.clone()).unwrap();
    journal.append(&[updated]).unwrap();
    drop(journal);
    let (_, reopened, _) = Journal::open(Box::new(store)).unwrap();
    assert_eq!((reopened.photo(id).unwrap().kind, reopened.photo(id).unwrap().format.as_str()), (MediaKind::Image, "PNG"));
}

/// A film note is a field an older build would drop without saying so, so a library from before it is upgraded (and
/// its files kept) at open, and the note a later change set is not lost.
#[test]
fn format_22_film_notes_survive_the_upgrade() {
    let (catalog, _, _) = legacy_parts();
    let id = catalog.photos().next().unwrap().id;
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(21, &catalog, ""));
    let mut meta = catalog.photo(id).unwrap().meta.clone();
    (meta.film_stock, meta.film_camera, meta.film_lens) = ("Portra 400".into(), "Pentax K1000".into(), "SMC 50mm f/2".into());
    files.set(LOG, format!("{}\n", encode_record(3, &Op::SetMeta { id, meta: Box::new(meta) })).into_bytes());

    let (_, reopened, report) = Journal::open(Box::new(files.clone())).unwrap();

    assert_eq!(report.upgraded_from, Some(21));
    let m = &reopened.photo(id).unwrap().meta;
    assert_eq!((m.film_stock.as_str(), m.film_camera.as_str(), m.film_lens.as_str()), ("Portra 400", "Pentax K1000", "SMC 50mm f/2"));
    assert_eq!(snapshot_version(&files), u64::from(VERSION));
}

#[test]
fn format_21_toning_controls_survive_the_upgrade() {
    let (catalog, _, _) = legacy_parts();
    let id = catalog.photos().next().unwrap().id;
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(21, &catalog, ""));
    let mut settings = (*catalog.photo(id).unwrap().develop).clone();
    let n = &mut settings.negative;
    (n.separation, n.highlight_hue, n.highlight_amount, n.highlight_reach) = (0.3, 40.0, 0.5, 20.0);
    (n.shadow_hue, n.shadow_amount, n.shadow_reach, n.mid_hue, n.mid_amount) = (210.0, 0.4, 25.0, 120.0, 0.2);
    (n.highlight_rolloff, n.shadow_rolloff) = (0.6, 0.7);
    let expected = n.clone();
    let set = Op::SetDevelop { id, settings: Arc::new(settings), label: "Toning".into(), edited: None };
    files.set(LOG, format!("{}\n", encode_record(3, &set)).into_bytes());

    let (journal, reopened, report) = Journal::open(Box::new(files.clone())).unwrap();

    assert_eq!(report.upgraded_from, Some(21));
    assert_eq!(reopened.photo(id).unwrap().develop.negative, expected);
    assert_eq!(snapshot_version(&files), u64::from(VERSION));
    drop(journal);
    let (_, again, _) = Journal::open(Box::new(files)).unwrap();
    assert_eq!(again.photo(id).unwrap().develop.negative, expected);
}

#[test]
fn format_18_measurement_border_survives_the_upgrade() {
    let (catalog, _, _) = legacy_parts();
    let id = catalog.photos().next().unwrap().id;
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(18, &catalog, ""));
    let mut settings = (*catalog.photo(id).unwrap().develop).clone();
    settings.negative.measure_border = 0.2;
    let set = Op::SetDevelop { id, settings: Arc::new(settings), label: "Border".into(), edited: None };
    files.set(LOG, format!("{}\n", encode_record(3, &set)).into_bytes());

    let (journal, reopened, report) = Journal::open(Box::new(files.clone())).unwrap();

    assert_eq!(report.upgraded_from, Some(18));
    assert_eq!(reopened.photo(id).unwrap().develop.negative.measure_border, 0.2);
    assert_eq!(snapshot_version(&files), u64::from(VERSION));
    drop(journal);
    let (_, again, _) = Journal::open(Box::new(files)).unwrap();
    assert_eq!(again.photo(id).unwrap().develop.negative.measure_border, 0.2);
}

/// A library written by a format 20 build (measured lens shading stored as attenuation, in its snapshot and its log)
/// opens in this build, is upgraded with its files kept, keeps its attenuation, and then journals the profile a photo
/// had when another app's sidecar was read (format 23), which replays. Before format 23 had its own number, a v20
/// snapshot was taken as this build's own format: not upgraded, nothing kept, so the build that wrote it would accept
/// the library and then refuse it at the first such record.
#[test]
fn format_20_library_with_measured_shading_is_upgraded_to_record_sidecar_profiles() {
    use serde_json::json;
    let (base, _, _) = legacy_parts();
    let id = base.photos().next().unwrap().id;
    let key = id.0.to_string();
    let attenuation = json!({"attenuation":[-0.8, -0.3, 0.05]});
    let lens = json!({"vignette":{"k":attenuation, "center":{"x":0.5, "y":0.5}, "radius":0.6}, "source":"database"});
    let mut snap = json!({"format":"lightcraft-catalog", "version":20, "seq":2, "catalog":base});
    snap["catalog"]["photos"][&key]["embedded_lens"] = lens.clone();
    let snap = serde_json::to_vec(&snap).unwrap();
    let mut logged = lens;
    logged["vignette"]["k"] = json!({"attenuation":[-0.5, -0.2, 0.01]});
    let logged: Box<lightcraft_develop::EmbeddedLens> = serde_json::from_value(logged).unwrap();
    let change = Op::SetEmbeddedLens { id, lens: Some(logged.clone()) };
    let log = format!("{}\n", encode_record(3, &change));
    let files = MemStore::new();
    files.set(SNAPSHOT, snap.clone());
    files.set(LOG, log.clone().into_bytes());

    let (mut journal, catalog, report) = Journal::open(Box::new(files.clone())).unwrap();

    assert_eq!((report.upgraded_from, report.replayed), (Some(20), 1));
    assert_eq!(report.kept, ["catalog.snap.v20-3", "catalog.log.v20-3"]);
    assert_eq!(files.get("catalog.snap.v20-3"), Some(snap), "the v20 files are kept byte for byte");
    assert_eq!(files.get("catalog.log.v20-3"), Some(log.into_bytes()));
    assert_eq!(snapshot_version(&files), u64::from(VERSION));
    assert_eq!(catalog.photo(id).unwrap().embedded_lens.as_deref(), Some(&*logged));
    let read = Op::SetSidecarReadProfile { id, profile: Some("lc.color".into()) };
    assert!(!journal.needs_snapshot_for(std::slice::from_ref(&read)));
    journal.append(std::slice::from_ref(&read)).unwrap();
    drop(journal);

    let (_, reopened, report) = Journal::open(Box::new(files)).unwrap();
    assert_eq!((report.upgraded_from, report.replayed), (None, 1));
    let photo = reopened.photo(id).unwrap();
    assert_eq!(photo.sidecar_read_profile.as_deref(), Some("lc.color"));
    assert_eq!(photo.embedded_lens.as_deref(), Some(&*logged), "the measured shading survives the upgrade");
}

#[test]
fn format_17_chosen_lens_survives_the_source_facts_upgrade() {
    use lightcraft_develop::{EmbeddedLens, LensSource};

    let (catalog, _, _) = legacy_parts();
    let id = catalog.photos().next().unwrap().id;
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(17, &catalog, ""));
    let chosen = Op::SetEmbeddedLens { id, lens: Some(Box::new(EmbeddedLens { source: LensSource::Chosen, ..Default::default() })) };
    files.set(LOG, format!("{}\n", encode_record(3, &chosen)).into_bytes());

    let (_, reopened, report) = Journal::open(Box::new(files.clone())).unwrap();

    assert_eq!(report.upgraded_from, Some(17));
    assert_eq!(reopened.photo(id).unwrap().embedded_lens.as_ref().map(|lens| lens.source), Some(LensSource::Chosen));
    assert_eq!(snapshot_version(&files), u64::from(VERSION));
}

#[test]
fn format_16_lens_stamps_survive_the_source_facts_upgrade() {
    let (catalog, _, _) = legacy_parts();
    let id = catalog.photos().next().unwrap().id;
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(16, &catalog, ""));
    let stamp = Op::SetLensChecked { id, checked: "1:old".into() };
    files.set(LOG, format!("{}\n", encode_record(3, &stamp)).into_bytes());

    let (_, reopened, report) = Journal::open(Box::new(files.clone())).unwrap();

    assert_eq!(report.upgraded_from, Some(16));
    assert_eq!(reopened.photo(id).unwrap().lens_checked, "1:old");
    assert_eq!(snapshot_version(&files), u64::from(VERSION));
}

#[test]
fn a_classifying_relink_is_saved_only_after_the_new_format_is_durable() {
    let (base, log, _) = legacy_parts();
    let files = MemStore::new();
    files.set(SNAPSHOT, format!("{{\"format\":\"lightcraft-catalog\",\"version\":15,\"seq\":2,\"catalog\":{}}}\n", base.to_snapshot()).into_bytes());
    files.set(LOG, log.into_bytes());
    let blocked = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, catalog, report) = Journal::open(Box::new(blocked)).unwrap();
    assert!(report.upgraded_from.is_none());
    let id = catalog.photos().next().unwrap().id;
    let op = Op::Batch {
        ops: vec![Op::Relink {
            id,
            file_name: "raw.dng".into(),
            source: Source::File { path: "/raw.dng".into() },
            format: Some("DNG".into()),
            kind: Some(MediaKind::Raw),
        }],
    };
    let before = files.get(LOG);
    assert!(journal.append(std::slice::from_ref(&op)).is_err());
    assert_eq!(files.get(LOG), before);
    assert!(journal.append(&[Op::SetRating { id, rating: 5 }]).is_ok(), "older operations remain writable");
    drop(journal);

    let (mut journal, mut base, _) = Journal::open(Box::new(files.clone())).unwrap();
    base.apply(op.clone()).unwrap();
    journal.append(&[op]).unwrap();
    drop(journal);
    let (_, reopened, _) = Journal::open(Box::new(files)).unwrap();
    assert_eq!(reopened.photo(id).unwrap(), base.photo(id).unwrap());
}

/// Given a library left at format 21 (its snapshot can't be written yet), when a film note or a smart album rule on a
/// film field is journaled, then the append is refused until the snapshot is durable (a format-21 build would drop the
/// note, and ignore the rule so the album widened), and an ordinary metadata change still saves.
#[test]
fn film_fields_wait_for_the_format_22_snapshot() {
    use crate::{Album, AlbumId, Filter, Rule, RuleSet};
    let (base, log, _) = legacy_parts();
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(21, &base, ""));
    files.set(LOG, log.into_bytes());
    let blocked = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, catalog, report) = Journal::open(Box::new(blocked)).unwrap();
    assert!(report.upgraded_from.is_none());
    let id = catalog.photos().next().unwrap().id;
    let mut film = catalog.photo(id).unwrap().meta.clone();
    film.film_lens = "SMC 50mm f/2".into();
    let rule = |field: &str| {
        let rule_set = RuleSet {
            rules: vec![Rule::Group {
                group: RuleSet { rules: vec![Rule::Field { field: field.into(), op: "contains".into(), value: "x".into() }], ..Default::default() },
            }],
            ..Default::default()
        };
        Filter { rule_set: Some(rule_set), ..Default::default() }
    };
    let refused = [
        Op::SetMeta { id, meta: Box::new(film) },
        Op::Batch { ops: vec![Op::SetAlbumRules { id: AlbumId(1), rules: Box::new(rule("filmStock")) }] },
        Op::SetAlbumRules { id: AlbumId(1), rules: Box::new(Filter { film_camera: Some("k1000".into()), ..Default::default() }) },
        Op::AddAlbum { album: Album { smart: Some(Box::new(rule("filmLens"))), ..Album::new(AlbumId(2), "Film") } },
    ];
    let before = files.get(LOG);
    for op in &refused {
        assert!(journal.append(std::slice::from_ref(op)).is_err(), "{op:?}");
    }
    assert_eq!(files.get(LOG), before);
    // A saved filter preset or a smart album is tried against the upgrade first when it names a film field.
    assert!(journal.needs_snapshot_for_filter(&rule("filmStock")));
    assert!(journal.needs_snapshot_for_filter(&Filter { film_lens: Some("50mm".into()), ..Default::default() }));
    assert!(!journal.needs_snapshot_for_filter(&rule("camera")));
    let plain = Op::SetMeta { id, meta: Box::new(catalog.photo(id).unwrap().meta.clone()) };
    journal.append(&[plain, Op::SetAlbumRules { id: AlbumId(1), rules: Box::new(rule("camera")) }]).unwrap();
}

// ---- an upgrade keeps what it replaces

/// Review of #4216: while a library is still in an older format, an edit that holds History's marked Import step is
/// logged under a tag no older build knows, so a build from format 15 to 21 refuses the library instead of reading the
/// step without its marker. This build reads it back with the marker.
#[test]
fn a_marked_history_step_is_logged_so_an_older_build_refuses_it() {
    let files = MemStore::new();
    let (base, _, _) = legacy_parts();
    let old_snap = format!("{{\"format\":\"lightcraft-catalog\",\"version\":19,\"seq\":2,\"catalog\":{}}}\n", base.to_snapshot());
    files.set(SNAPSHOT, old_snap.as_bytes().to_vec());
    let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, mut catalog, _) = Journal::open(Box::new(store)).unwrap();
    let seq = journal.seq();
    let id = catalog.photos().next().unwrap().id;
    let step = HistoryStep { label: IMPORT_STEP.into(), settings: std::sync::Arc::new(DevelopSettings::default()), start: true };
    let marked = Op::Batch { ops: vec![Op::PushHistory { id, step }] };
    catalog.apply(marked.clone()).unwrap();
    journal.append(std::slice::from_ref(&marked)).unwrap();
    let log = String::from_utf8(files.get(LOG).unwrap()).unwrap();
    let line = log.lines().last().unwrap();
    assert_eq!(journal::decode_record(line), Some((seq + 1, marked.clone())), "this build reads it");
    // A build from format 15 to 21 reads the body as an Op, else as a pinned denoiser change.
    let body = line.split_once(",\"op\":").unwrap().1.strip_suffix('}').unwrap();
    let tag = serde_json::from_str::<serde_json::Value>(body).unwrap()["op"].clone();
    assert!(serde_json::from_str::<Op>(body).is_err() && tag != "pinnedDenoise", "an older build can't read it: {tag}");

    let crashed = MemStore::new();
    crashed.set(SNAPSHOT, old_snap.into_bytes());
    crashed.set(LOG, log.into_bytes());
    let (_, reopened, _) = Journal::open(Box::new(crashed)).unwrap();
    assert!(reopened.photo(id).unwrap().history.last().is_some_and(|h| h.start), "the replayed step keeps its marker");
}

/// A store whose writes of some files fail.
struct Refusing {
    files: MemStore,
    refuse: fn(&str) -> bool,
}

impl Store for Refusing {
    fn read(&mut self, name: &str) -> std::io::Result<Option<Vec<u8>>> {
        self.files.read(name)
    }
    fn write_atomic(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
        if (self.refuse)(name) {
            return Err(std::io::Error::other("disk full"));
        }
        self.files.write_atomic(name, data)
    }
    fn write_new_with(&mut self, name: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>) -> std::io::Result<u64> {
        if (self.refuse)(name) {
            return Err(std::io::Error::other("disk full"));
        }
        self.files.write_new_with(name, fill)
    }
    fn append(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
        self.files.append(name, data)
    }
    fn truncate(&mut self, name: &str, len: u64) -> std::io::Result<()> {
        self.files.truncate(name, len)
    }
    fn remove(&mut self, name: &str) -> std::io::Result<()> {
        self.files.remove(name)
    }
    fn describe(&self) -> String {
        "refusing".into()
    }
}

/// The new library's linked action policy becomes effective only when its initial
/// snapshot is durable. A log-only library preserves the old exact-file default.
#[test]
fn a_failed_new_snapshot_keeps_exact_file_action_scope_after_replay() {
    let m = MemStore::new();
    let store = Refusing { files: m.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, mut catalog, report) = Journal::open(Box::new(store)).unwrap();
    assert!(report.created);
    assert!(!catalog.settings().pairs, "do not widen gestures using an unsaved policy");
    assert!(m.get(SNAPSHOT).is_none());
    let add = photo(&mut catalog);
    catalog.apply(add.clone()).unwrap();
    journal.append(&[add]).unwrap();
    drop(journal);
    let (_, reopened, report) = Journal::open(Box::new(m)).unwrap();
    assert!(!report.created);
    assert!(!reopened.settings().pairs);
    assert_eq!(reopened.to_snapshot(), catalog.to_snapshot());
}

/// A dropped write acknowledgement can mean that the policy reached the store.
/// Do not allow a session with a guessed, potentially different action scope.
#[test]
fn a_new_snapshot_with_uncertain_acknowledgement_refuses_the_open() {
    struct Landed(MemStore);
    impl Store for Landed {
        fn read(&mut self, name: &str) -> std::io::Result<Option<Vec<u8>>> {
            self.0.read(name)
        }
        fn write_atomic(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
            self.0.write_atomic(name, data)?;
            Err(std::io::Error::other("acknowledgement lost"))
        }
        fn append(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
            self.0.append(name, data)
        }
        fn truncate(&mut self, name: &str, len: u64) -> std::io::Result<()> {
            self.0.truncate(name, len)
        }
        fn describe(&self) -> String {
            "landed".into()
        }
    }
    let m = MemStore::new();
    assert!(Journal::open(Box::new(Landed(m.clone()))).is_err());
    assert!(m.get(LOG).is_none(), "the refused open added no log records");
    let (_, reopened, report) = Journal::open(Box::new(m)).unwrap();
    assert!(!report.created);
    assert!(reopened.settings().pairs, "a normal reopen reads the recorded policy");
}

/// The library `fixtures/v<N>-catalog.*` holds, written by the build of format `N`.
fn fixture(version: u32) -> Option<(&'static str, &'static str)> {
    match version {
        6 => Some((include_str!("fixtures/v6-catalog.snap.json"), include_str!("fixtures/v6-catalog.log.jsonl"))),
        _ => None,
    }
}

/// A format 6 library (the fixture) in a store.
fn v6_library() -> (MemStore, Vec<u8>, Vec<u8>) {
    let (snap, log) = fixture(6).unwrap();
    let m = MemStore::new();
    m.set(SNAPSHOT, snap.as_bytes().to_vec());
    m.set(LOG, log.as_bytes().to_vec());
    (m, snap.as_bytes().to_vec(), log.as_bytes().to_vec())
}

/// Given a library in an older format, when it is opened (which rewrites it in this build's
/// format, and older builds can't read that), then the files it was are kept beside it, byte for
/// byte, under names that say their format and the change they end at; the report names them;
/// and put back under their own names they are the library as it was.
#[test]
fn an_upgrade_keeps_the_files_it_replaces() {
    let (m, snap, log) = v6_library();
    let (_, upgraded, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert_eq!(r.upgraded_from, Some(6));
    assert_eq!(r.kept, ["catalog.snap.v6-8", "catalog.log.v6-8"]);
    assert_eq!((m.get("catalog.snap.v6-8"), m.get("catalog.log.v6-8")), (Some(snap.clone()), Some(log.clone())));
    assert_eq!(snapshot_version(&m), u64::from(VERSION));

    // the way back: the kept files under their own names
    let back = MemStore::new();
    back.set(SNAPSHOT, m.get("catalog.snap.v6-8").unwrap());
    back.set(LOG, m.get("catalog.log.v6-8").unwrap());
    assert_eq!(snapshot_version(&back), 6);
    let (_, mut as_it_was, _) = Journal::open(Box::new(back)).unwrap();
    as_it_was.revision = upgraded.revision;
    assert_eq!(as_it_was, upgraded);
}

/// Given a library that is in this build's format already, or a new one, when it is opened,
/// then nothing is kept: there is nothing an older build could have read.
#[test]
fn nothing_is_kept_without_an_upgrade() {
    let m = MemStore::new();
    let (_, _, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert!(r.created && r.kept.is_empty());
    let (_, _, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert!(r.kept.is_empty() && r.upgraded_from.is_none());
    assert_eq!(m.files.lock().unwrap().keys().collect::<Vec<_>>(), [SNAPSHOT]);
}

/// Given a library from before snapshots (only a log), when it is opened, then the log is kept
/// (as format 0: there was no number yet) and no snapshot is made up for it.
#[test]
fn an_upgrade_of_a_log_only_library_keeps_the_log() {
    let mut c = Catalog::new();
    let op = photo(&mut c);
    let log = format!("{}\n", encode_record(1, &op)).into_bytes();
    let m = MemStore::new();
    m.set(LOG, log.clone());
    let (_, _, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert_eq!((r.upgraded_from, r.kept.as_slice()), (Some(0), ["catalog.log.v0-1".to_string()].as_slice()));
    assert_eq!(m.get("catalog.log.v0-1"), Some(log));
    assert_eq!(m.get("catalog.snap.v0-1"), None);
}

/// Given an older library whose files can't be kept (the disk is full), when it is opened, then
/// it is not upgraded without its way back: it opens as it is, with its files as they were and
/// nothing half kept, and is upgraded once there is room.
#[test]
fn a_library_that_cannot_be_kept_is_not_upgraded() {
    let (m, snap, log) = v6_library();
    let store = Refusing { files: m.clone(), refuse: |name| name.starts_with("catalog.log.v") };
    let (_, c, r) = Journal::open(Box::new(store)).unwrap();
    assert_eq!((c.photos().count(), r.upgraded_from, r.kept.len()), (3, None, 0));
    assert_eq!((m.get(SNAPSHOT), m.get(LOG)), (Some(snap), Some(log)));
    assert_eq!(m.files.lock().unwrap().keys().collect::<Vec<_>>(), [LOG, SNAPSHOT], "nothing half kept");

    let (_, c, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert_eq!((c.photos().count(), r.upgraded_from, r.kept.len()), (3, Some(6), 2));
}

/// Given an older library on disk whose files can't be kept (the staging name of the second is taken by a directory,
/// so the first was written and must be removed again), when it is opened, then it is not upgraded, and no copy or
/// half-written staging file of the files it tried to keep is left lying about in the library's folder.
#[test]
fn a_library_on_disk_that_cannot_be_kept_leaves_nothing_lying_about() {
    let dir = std::env::temp_dir().join(format!("lc-keep-fails-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("catalog.log.v6-8.tmp")).unwrap();
    let (snap, log) = fixture(6).unwrap();
    std::fs::write(dir.join(SNAPSHOT), snap).unwrap();
    std::fs::write(dir.join(LOG), log).unwrap();

    let (_, c, r) = Journal::open(Box::new(FsStore::open(&dir).unwrap())).unwrap();
    assert_eq!((c.photos().count(), r.upgraded_from, r.kept.len()), (3, None, 0));
    let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, [LOG, "catalog.log.v6-8.tmp", SNAPSHOT], "nothing but the library and the name that was taken");
    assert_eq!(std::fs::read(dir.join(SNAPSHOT)).unwrap(), snap.as_bytes());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Older builds would show all image formats if the library failed to upgrade in place.
#[test]
fn jpeg_smart_albums_wait_for_a_current_snapshot() {
    let (base, _, _) = legacy_parts();
    for version in [20, 25, 27, 28] {
        let files = MemStore::new();
        files.set(SNAPSHOT, snap_at(version, &base, ""));
        let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
        let (mut journal, mut c, _) = Journal::open(Box::new(store)).unwrap();
        let mut album = Album::new(c.alloc_album_id(), "JPEG only");
        let id = album.id;
        let rules = Box::new(Filter { jpeg_only: true, ..Default::default() });
        album.smart = Some(rules.clone());
        let before = files.get(LOG);
        let add = Op::AddAlbum { album };
        assert!(journal.append(std::slice::from_ref(&add)).is_err(), "format {version}");
        assert!(journal.append(&[Op::SetAlbumRules { id, rules }]).is_err());
        assert_eq!(files.get(LOG), before);
        drop(journal);

        let (mut journal, _, upgrade) = Journal::open(Box::new(files.clone())).unwrap();
        assert_eq!(upgrade.upgraded_from, Some(version));
        journal.append(&[add]).unwrap();
        drop(journal);
        let (_, reopened, _) = Journal::open(Box::new(files)).unwrap();
        assert!(reopened.album(id).unwrap().smart.as_ref().unwrap().jpeg_only);
    }
}

/// A format 18 reader would accept these records but treat the smart album as unfiltered.
#[test]
fn missing_metadata_smart_albums_wait_for_a_current_snapshot() {
    let (base, log, _) = legacy_parts();
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(18, &base, ""));
    files.set(LOG, log.into_bytes());
    let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, mut c, _) = Journal::open(Box::new(store)).unwrap();
    let mut album = Album::new(c.alloc_album_id(), "No caption");
    let id = album.id;
    let rules = Box::new(Filter { missing: Some("caption".into()), ..Default::default() });
    album.smart = Some(rules.clone());
    let add = Op::AddAlbum { album };
    let change = Op::Batch { ops: vec![Op::SetAlbumRules { id, rules }] };
    let before = files.get(LOG);
    assert!(journal.append(std::slice::from_ref(&add)).is_err());
    assert!(journal.append(&[change]).is_err());
    assert_eq!(files.get(LOG), before);
    drop(journal);

    let (mut journal, _, upgrade) = Journal::open(Box::new(files.clone())).unwrap();
    assert_eq!(upgrade.upgraded_from, Some(18));
    journal.append(&[add]).unwrap();
    drop(journal);
    let (_, reopened, _) = Journal::open(Box::new(files)).unwrap();
    assert_eq!(reopened.album(id).unwrap().smart.as_ref().unwrap().missing.as_deref(), Some("caption"));
}

#[test]
fn nested_missing_rules_wait_for_the_upgrade_but_older_rules_still_append() {
    let (base, log, _) = legacy_parts();
    let grouped = |field: &str, value: &str| -> Box<Filter> {
        serde_json::from_value(serde_json::json!({"ruleSet":{"rules":[
            {"group":{"match":"none","rules":[{"field":field, "op":"is", "value":value}]}}
        ]}}))
        .unwrap()
    };
    for version in 18..=20 {
        let files = MemStore::new();
        files.set(SNAPSHOT, snap_at(version, &base, ""));
        files.set(LOG, log.as_bytes().to_vec());
        let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
        let (mut journal, mut c, _) = Journal::open(Box::new(store)).unwrap();
        let id = c.alloc_album_id();
        let mut album = Album::new(id, "With caption");
        album.smart = Some(grouped("missing", "caption"));
        let before = files.get(LOG);
        assert!(journal.append(&[Op::AddAlbum { album: album.clone() }]).is_err(), "format {version}");
        assert_eq!(files.get(LOG), before);
        album.smart = Some(grouped("flag", "pick"));
        journal.append(&[Op::AddAlbum { album }]).unwrap();
        let before = files.get(LOG);
        let edit = Op::SetAlbumRules { id, rules: grouped("missing", "caption") };
        assert!(journal.append(&[Op::Batch { ops: vec![edit] }]).is_err(), "format {version}");
        assert_eq!(files.get(LOG), before);
    }

    // A reader that understands missing metadata can still read these rules,
    // even while the snapshot for JPEG-only filters is blocked.
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(21, &base, ""));
    let store = Refusing { files, refuse: |name| name == SNAPSHOT };
    let (mut journal, mut c, _) = Journal::open(Box::new(store)).unwrap();
    let mut album = Album::new(c.alloc_album_id(), "With caption");
    album.smart = Some(grouped("missing", "caption"));
    journal.append(&[Op::AddAlbum { album }]).unwrap();
}

/// Given an older library whose upgrade can't be written, when it is opened, then it opens as it
/// was, with no copy of it left lying about: there is nothing to go back from.
#[test]
fn a_failed_upgrade_leaves_no_copy() {
    let (m, snap, log) = v6_library();
    let store = Refusing { files: m.clone(), refuse: |name| name == SNAPSHOT };
    let (_, c, r) = Journal::open(Box::new(store)).unwrap();
    assert_eq!((c.photos().count(), r.upgraded_from, r.kept.len()), (3, None, 0));
    assert_eq!((m.get(SNAPSHOT), m.get(LOG)), (Some(snap), Some(log)));
    assert_eq!(m.files.lock().unwrap().keys().collect::<Vec<_>>(), [LOG, SNAPSHOT]);
}

/// Given an older library whose upgrade is written but whose log then can't be emptied, when it
/// is opened, then it is upgraded all the same (the log's changes are in the snapshot, and are
/// passed over when it is read), and the files it was are kept: its way back is not thrown away
/// because something failed after the upgrade.
#[test]
fn an_upgrade_that_is_written_keeps_its_copies_whatever_fails_after() {
    let (m, snap, log) = v6_library();
    let store = Refusing { files: m.clone(), refuse: |name| name == LOG };
    let (_, c, r) = Journal::open(Box::new(store)).unwrap();
    assert_eq!((c.photos().count(), r.upgraded_from), (3, Some(6)));
    assert_eq!(r.kept, ["catalog.snap.v6-8", "catalog.log.v6-8"]);
    assert_eq!((m.get("catalog.snap.v6-8"), m.get("catalog.log.v6-8")), (Some(snap), Some(log.clone())));
    assert_eq!(snapshot_version(&m), u64::from(VERSION));
    // the log it could not empty is all in the snapshot
    assert_eq!(m.get(LOG), Some(log));
    let (_, mut again, r) = Journal::open(Box::new(m)).unwrap();
    again.revision = c.revision;
    assert_eq!((again, r.replayed, r.upgraded_from), (c, 0, None));
}

/// Given an older library whose log is damaged, when it is opened (which saves what could be
/// read in this build's format), then that is an upgrade like any other: the snapshot it was is
/// kept beside the damaged log.
#[test]
fn a_damaged_older_library_keeps_its_snapshot() {
    let (m, snap, log) = v6_library();
    // a record in the middle that is not what was written, with good ones after it
    let mut lines: Vec<String> = String::from_utf8(log).unwrap().lines().map(str::to_string).collect();
    lines[1] = lines[1].replacen("\"crc\":", "\"crc\":1", 1);
    let damaged = format!("{}\n", lines.join("\n")).into_bytes();
    m.set(LOG, damaged.clone());
    let (_, _, r) = Journal::open(Box::new(m.clone())).unwrap();
    let kept_log = r.damaged.clone().expect("damaged");
    assert_eq!((r.upgraded_from, r.kept.as_slice()), (Some(6), ["catalog.snap.v6-4".to_string()].as_slice()), "{r:?}");
    assert_eq!((m.get("catalog.snap.v6-4"), m.get(&kept_log)), (Some(snap), Some(damaged)));
    assert_eq!(snapshot_version(&m), u64::from(VERSION));
}

const EARLIER_COPIES: [&str; 3] = ["catalog.snap.v6-4", "catalog.log.damaged-4", "catalog.log.damaged-4-2"];

fn damaged_v6_with_earlier_copies() -> (MemStore, Vec<u8>, Vec<u8>) {
    let (m, snap, log) = v6_library();
    let mut lines: Vec<String> = String::from_utf8(log).unwrap().lines().map(str::to_string).collect();
    lines[1] = lines[1].replacen("\"crc\":", "\"crc\":1", 1);
    let damaged = format!("{}\n", lines.join("\n")).into_bytes();
    m.set(LOG, damaged.clone());
    for name in EARLIER_COPIES {
        m.set(name, b"earlier copy".to_vec());
    }
    (m, snap, damaged)
}

/// Given an older library whose log is damaged, when the upgrade is written but the damaged log
/// can't be replaced, then the library is refused (working in it would add changes after the
/// damage, where the next open would not read them). The refusal names the two files kept for
/// this upgrade even when their suffixes differ. It opens, repaired, once the log can be written.
/// The pairing stays on disk after a clean reopen, when there is no upgrade or damage report.
#[test]
fn a_damaged_older_library_is_not_worked_in_with_its_damaged_log_in_place() {
    let (m, snap, damaged) = damaged_v6_with_earlier_copies();
    let kept_snap = "catalog.snap.v6-4-2";
    let kept_log = "catalog.log.damaged-4-3";
    let pair = format!("{kept_snap}.with-{kept_log}.txt");
    let names = format!("{kept_snap}\n{kept_log}\n");
    let store = Refusing { files: m.clone(), refuse: |name| name == LOG };
    let e = Journal::open(Box::new(store)).err().expect("refused");
    assert!(matches!(&e, CatalogError::Io(why) if why.contains("damaged log") && why.contains(kept_snap) && why.contains(kept_log)), "{e}");
    assert_eq!(snapshot_version(&m), u64::from(VERSION));
    assert_eq!((m.get(kept_snap), m.get(kept_log)), (Some(snap.clone()), Some(damaged.clone())), "its way back stays");
    assert_eq!(m.get(&pair).as_deref(), Some(names.as_bytes()));

    let (_, c, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert_eq!(c.photos().count(), 3);
    assert!(r.damaged.is_some() && m.get(LOG).unwrap().is_empty(), "{r:?}");

    let (_, _, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert!(r.damaged.is_none() && r.upgraded_from.is_none() && r.kept.is_empty(), "{r:?}");
    assert_eq!(m.get(&pair).as_deref(), Some(names.as_bytes()));
    assert_eq!((m.get(kept_snap), m.get(kept_log)), (Some(snap), Some(damaged)), "its way back stays");
    for name in EARLIER_COPIES {
        assert_eq!(m.get(name).as_deref(), Some(b"earlier copy".as_slice()), "{name}");
    }
}

/// An upgrade that fails before replacing the active snapshot leaves its pairing usable.
#[test]
fn a_damaged_upgrade_reuses_its_pairing_after_the_snapshot_write_fails() {
    let (m, snap, damaged) = damaged_v6_with_earlier_copies();
    let kept_snap = "catalog.snap.v6-4-2";
    let kept_log = "catalog.log.damaged-4-3";
    let pair = format!("{kept_snap}.with-{kept_log}.txt");
    let names = format!("{kept_snap}\n{kept_log}\n");
    let store = Refusing { files: m.clone(), refuse: |name| name == SNAPSHOT };
    assert!(Journal::open(Box::new(store)).is_err());
    assert_eq!((m.get(SNAPSHOT), m.get(LOG)), (Some(snap.clone()), Some(damaged.clone())));
    assert_eq!((m.get(kept_snap), m.get(kept_log)), (Some(snap), Some(damaged)));
    assert_eq!(m.get(&pair).as_deref(), Some(names.as_bytes()));

    let store = Refusing { files: m.clone(), refuse: |name| name.ends_with(".txt") };
    let (_, _, r) = Journal::open(Box::new(store)).unwrap();
    assert_eq!(r.upgraded_from, Some(6));
    assert_eq!(r.kept, [kept_snap]);
    assert_eq!(r.damaged.as_deref(), Some(kept_log));
    assert_eq!(m.get(&pair).as_deref(), Some(names.as_bytes()));
}

/// Given an older library whose upgrade fails in a way that leaves it unknown whether it was
/// written (the snapshot can't be read afterwards), then the files it was are kept: the way
/// back is given up only when the library is known to be as it was. When recovering a damaged
/// log, the refusal names the kept files even when their suffixes differ.
#[test]
fn an_upgrade_that_cannot_be_checked_keeps_its_copies() {
    /// Fails the write of the snapshot, and every read of it after that.
    struct Blind {
        files: MemStore,
        failed: bool,
    }
    impl Store for Blind {
        fn read(&mut self, name: &str) -> std::io::Result<Option<Vec<u8>>> {
            if self.failed && name == SNAPSHOT {
                return Err(std::io::Error::other("unreadable"));
            }
            self.files.read(name)
        }
        fn write_atomic(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
            if name == SNAPSHOT {
                self.failed = true;
                return Err(std::io::Error::other("the share went away"));
            }
            self.files.write_atomic(name, data)
        }
        fn write_new_with(&mut self, name: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>) -> std::io::Result<u64> {
            self.files.write_new_with(name, fill)
        }
        fn append(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
            self.files.append(name, data)
        }
        fn truncate(&mut self, name: &str, len: u64) -> std::io::Result<()> {
            self.files.truncate(name, len)
        }
        fn remove(&mut self, name: &str) -> std::io::Result<()> {
            self.files.remove(name)
        }
        fn describe(&self) -> String {
            "blind".into()
        }
    }
    let (m, snap, log) = v6_library();
    let e = Journal::open(Box::new(Blind { files: m.clone(), failed: false })).err().expect("refused");
    assert!(matches!(&e, CatalogError::Io(why) if why.contains("can't be told")), "{e}");
    assert_eq!((m.get("catalog.snap.v6-8"), m.get("catalog.log.v6-8")), (Some(snap), Some(log)));

    let (m, snap, damaged) = damaged_v6_with_earlier_copies();
    let kept_snap = "catalog.snap.v6-4-2";
    let kept_log = "catalog.log.damaged-4-3";
    let e = Journal::open(Box::new(Blind { files: m.clone(), failed: false })).err().expect("refused");
    let CatalogError::Io(why) = e else { panic!("{e}") };
    assert!(why.contains("could not verify whether the upgrade"), "{why}");
    assert!(why.contains(&format!("\"{kept_snap}\"")) && why.contains(&format!("\"{kept_log}\"")), "{why}");
    assert_eq!((m.get(kept_snap), m.get(kept_log)), (Some(snap), Some(damaged)));
    for name in EARLIER_COPIES {
        assert_eq!(m.get(name).as_deref(), Some(b"earlier copy".as_slice()), "{name}");
    }
}

/// Given an older library that was not upgraded at open (its files can't be kept), when a later
/// snapshot would upgrade it (a compaction, or closing), then that snapshot is not written: the
/// library stays as it was, with nothing half kept, and is never upgraded without its way back.
#[test]
fn a_library_that_could_not_be_kept_is_not_upgraded_by_a_later_snapshot_either() {
    let (m, snap, log) = v6_library();
    let store = Refusing { files: m.clone(), refuse: |name| name.starts_with("catalog.log.v") };
    let (mut j, c, r) = Journal::open(Box::new(store)).unwrap();
    assert_eq!(r.upgraded_from, None);
    assert!(j.snapshot(&c).is_err(), "closing");
    assert!(j.snapshot_in_background(&c).is_err(), "a compaction");
    assert_eq!((m.get(SNAPSHOT), m.get(LOG)), (Some(snap), Some(log)));
    assert_eq!(m.files.lock().unwrap().keys().collect::<Vec<_>>(), [LOG, SNAPSHOT], "nothing half kept");
}

/// Given an older library whose upgrade could not be written at open (a full disk), when a later
/// snapshot is written (the disk has room again), then the files it was are kept first, as the
/// open would have kept them, and the library is upgraded.
#[test]
fn a_library_left_in_its_old_format_keeps_its_files_when_a_later_snapshot_upgrades_it() {
    static FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    let (m, snap, log) = v6_library();
    let store = Refusing { files: m.clone(), refuse: |name| name == SNAPSHOT && FULL.load(std::sync::atomic::Ordering::SeqCst) };
    let (mut j, c, r) = Journal::open(Box::new(store)).unwrap();
    assert_eq!((r.upgraded_from, r.kept.len()), (None, 0));
    assert!(j.snapshot(&c).is_err(), "still full");
    assert_eq!(m.files.lock().unwrap().keys().collect::<Vec<_>>(), [LOG, "catalog.log.v6-8", SNAPSHOT, "catalog.snap.v6-8"], "kept, not upgraded");
    FULL.store(false, std::sync::atomic::Ordering::SeqCst);
    j.snapshot(&c).unwrap();
    assert_eq!((m.get("catalog.snap.v6-8"), m.get("catalog.log.v6-8")), (Some(snap), Some(log)));
    assert_eq!(snapshot_version(&m), u64::from(VERSION));
}

/// Given an older library whose log is damaged and whose snapshot can't be kept, when it is
/// opened, then it is refused and left as it was (it is not repaired without its way back).
#[test]
fn a_damaged_older_library_whose_snapshot_cannot_be_kept_is_refused() {
    let (m, snap, log) = v6_library();
    let mut lines: Vec<String> = String::from_utf8(log).unwrap().lines().map(str::to_string).collect();
    lines[1] = lines[1].replacen("\"crc\":", "\"crc\":1", 1);
    let damaged = format!("{}\n", lines.join("\n")).into_bytes();
    m.set(LOG, damaged.clone());
    let store = Refusing { files: m.clone(), refuse: |name| name.starts_with("catalog.snap.v") };
    let e = Journal::open(Box::new(store)).err().expect("refused");
    assert!(matches!(&e, CatalogError::Io(why) if why.contains("can't be kept")), "{e}");
    assert_eq!((m.get(SNAPSHOT), m.get(LOG)), (Some(snap), Some(damaged)));
}

/// Given an older library that was not upgraded at open (its files can't be kept), when a later
/// snapshot upgrades it, then the files that snapshot kept are told once, after it is written
/// (not before, not for a snapshot that failed, and the open's report has none).
#[test]
fn the_files_a_later_snapshot_keeps_are_told_once_it_is_written() {
    static FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    let (m, _, _) = v6_library();
    let store = Refusing { files: m.clone(), refuse: |name| name == SNAPSHOT && FULL.load(std::sync::atomic::Ordering::SeqCst) };
    let (mut j, c, r) = Journal::open(Box::new(store)).unwrap();
    assert!(r.kept.is_empty());
    assert!(j.snapshot(&c).is_err(), "still full");
    assert!(j.take_kept().is_empty(), "kept for a snapshot that is not written: nothing to tell yet");
    FULL.store(false, std::sync::atomic::Ordering::SeqCst);
    j.snapshot(&c).unwrap();
    assert_eq!(j.take_kept(), ["catalog.snap.v6-8", "catalog.log.v6-8"]);
    assert!(j.take_kept().is_empty(), "once");
}

/// Given a library opened in its old format (its upgrade could not be written) that is then
/// changed, in this build's ops, before any snapshot is tried, when a later snapshot upgrades it,
/// then the files kept are the library as it was at open, under the names the open would have
/// given them: not the log as it is now, and nothing piles up. (An older build can read them
/// whatever was appended since.)
#[test]
fn files_kept_by_a_later_snapshot_are_the_library_as_it_was_at_open() {
    static FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    let (m, snap, log) = v6_library();
    let store = Refusing { files: m.clone(), refuse: |name| name == SNAPSHOT && FULL.load(std::sync::atomic::Ordering::SeqCst) };
    let (mut j, c, _) = Journal::open(Box::new(store)).unwrap();
    j.append(&[Op::SetLabelName { label: ColorLabel::ALL[0], name: Some("x".into()) }]).unwrap();
    assert!(m.get(LOG).unwrap().len() > log.len(), "the log has grown");
    assert!(j.snapshot(&c).is_err(), "still full");
    FULL.store(false, std::sync::atomic::Ordering::SeqCst);
    j.snapshot(&c).unwrap();
    assert_eq!(j.take_kept(), ["catalog.snap.v6-8", "catalog.log.v6-8"]);
    assert_eq!((m.get("catalog.snap.v6-8"), m.get("catalog.log.v6-8")), (Some(snap), Some(log)));
    let files = m.files.lock().unwrap();
    assert_eq!(files.keys().filter(|k| k.contains(".v6-")).count(), 2, "{:?}", files.keys());
}

/// Given a library left in its old format whose snapshot is in this build's format already (a
/// write that landed and reported a failure, before anything was kept), when snapshots are
/// written, then each of them works: the upgrade is done, with nothing to keep (the old files
/// are gone from under that name), and nothing is refused until the library is reopened.
#[test]
fn a_snapshot_that_landed_is_the_upgrade_done() {
    static FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    let (m, _, log) = v6_library();
    let store = Refusing { files: m.clone(), refuse: |name| name == SNAPSHOT && FULL.load(std::sync::atomic::Ordering::SeqCst) };
    let (mut j, c, _) = Journal::open(Box::new(store)).unwrap();
    FULL.store(false, std::sync::atomic::Ordering::SeqCst);
    m.set(SNAPSHOT, format!("{{\"format\":\"lightcraft-catalog\",\"version\":{VERSION},\"seq\":8,\"catalog\":{}}}\n", c.to_snapshot()).into_bytes());
    j.snapshot(&c).unwrap();
    j.snapshot(&c).unwrap();
    assert!(j.take_kept().is_empty());
    assert_eq!(snapshot_version(&m), u64::from(VERSION));
    assert!(!m.files.lock().unwrap().keys().any(|k| k.contains(".v6-")), "nothing kept from a snapshot that is not the old one");
    let _ = log;
}

/// Given a library left in its old format, when a snapshot lands after its files were kept but
/// reports a failure, and the snapshot is tried again, then the retry goes through, and the files
/// told are the old library, not the snapshot that is there now.
#[test]
fn a_snapshot_that_landed_after_its_files_were_kept_is_tried_again() {
    static LAND: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    struct Landing {
        inner: Refusing,
    }
    impl Store for Landing {
        fn read(&mut self, name: &str) -> std::io::Result<Option<Vec<u8>>> {
            self.inner.read(name)
        }
        fn write_atomic(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
            use std::sync::atomic::Ordering::SeqCst;
            if name == SNAPSHOT && LAND.load(SeqCst) == 1 {
                // lands, and says it did not (the share dropped the answer)
                self.inner.files.write_atomic(name, data)?;
                LAND.store(2, SeqCst);
                return Err(std::io::Error::other("the share went away"));
            }
            self.inner.write_atomic(name, data)
        }
        fn append(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
            self.inner.append(name, data)
        }
        fn truncate(&mut self, name: &str, len: u64) -> std::io::Result<()> {
            self.inner.truncate(name, len)
        }
        fn remove(&mut self, name: &str) -> std::io::Result<()> {
            self.inner.remove(name)
        }
        fn describe(&self) -> String {
            "landing".into()
        }
    }
    let (m, snap, log) = v6_library();
    let store =
        Landing { inner: Refusing { files: m.clone(), refuse: |name| name == SNAPSHOT && LAND.load(std::sync::atomic::Ordering::SeqCst) == 0 } };
    let (mut j, c, _) = Journal::open(Box::new(store)).unwrap();
    LAND.store(1, std::sync::atomic::Ordering::SeqCst);
    assert!(j.snapshot(&c).is_err(), "landed, and said it did not");
    assert_eq!(snapshot_version(&m), u64::from(VERSION), "it did land");
    // the upgrade landed: its way back is told now, not only after a later snapshot succeeds
    assert_eq!(j.take_kept(), ["catalog.snap.v6-8", "catalog.log.v6-8"]);
    j.snapshot(&c).unwrap();
    assert_eq!((m.get("catalog.snap.v6-8"), m.get("catalog.log.v6-8")), (Some(snap), Some(log)), "the old library, not the snapshot that landed");
    assert!(j.take_kept().is_empty(), "told once");
}

/// Given a library left in its old format whose snapshot failed after its files were kept, when
/// the snapshot is tried again (a compaction retries as the log grows), then the files are not
/// copied again: a large library is not written out in full at every retry.
#[test]
fn files_kept_for_a_failed_snapshot_are_not_written_again_on_a_retry() {
    static FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    let (m, _, _) = v6_library();
    let store = Refusing { files: m.clone(), refuse: |name| name == SNAPSHOT && FULL.load(std::sync::atomic::Ordering::SeqCst) };
    let (mut j, c, _) = Journal::open(Box::new(store)).unwrap();
    assert!(j.snapshot(&c).is_err());
    m.set("catalog.snap.v6-8", b"marker".to_vec());
    assert!(j.snapshot(&c).is_err(), "still full");
    assert_eq!(m.get("catalog.snap.v6-8"), Some(b"marker".to_vec()), "not written again");
    FULL.store(false, std::sync::atomic::Ordering::SeqCst);
    j.snapshot(&c).unwrap();
    assert_eq!(j.take_kept(), ["catalog.snap.v6-8", "catalog.log.v6-8"]);
}

/// Given a library restored from an older backup that reaches the same format and change as a set
/// kept before (other bytes under the same names), when it is upgraded, then the set kept before is
/// left as it was, and the new files are kept beside it, both under names ending `-2`.
#[test]
fn files_kept_before_are_never_overwritten() {
    let (m, snap, log) = v6_library();
    m.set("catalog.snap.v6-8", b"an earlier snapshot".to_vec());
    m.set("catalog.log.v6-8", b"an earlier log".to_vec());
    let (_, _, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert_eq!((r.upgraded_from, r.kept.as_slice()), (Some(6), ["catalog.snap.v6-8-2".to_string(), "catalog.log.v6-8-2".to_string()].as_slice()));
    assert_eq!((m.get("catalog.snap.v6-8"), m.get("catalog.log.v6-8")), (Some(b"an earlier snapshot".to_vec()), Some(b"an earlier log".to_vec())));
    assert_eq!((m.get("catalog.snap.v6-8-2"), m.get("catalog.log.v6-8-2")), (Some(snap), Some(log)));
}

/// Given that set and a copy of it with the same name taken too, when the library is upgraded, then the next free name is used.
#[test]
fn the_next_free_name_is_used_when_several_are_taken() {
    let (m, snap, _) = v6_library();
    for name in ["catalog.snap.v6-8", "catalog.snap.v6-8-2"] {
        m.set(name, name.as_bytes().to_vec());
    }
    let (_, _, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert_eq!(r.kept, ["catalog.snap.v6-8-3", "catalog.log.v6-8-3"]);
    assert_eq!(m.get("catalog.snap.v6-8-3"), Some(snap));
}

/// Given kept files that are there already, byte for byte the same (an earlier open of this very library), when it is
/// opened, then they are the copy: nothing is written under another name.
#[test]
fn kept_files_that_are_there_already_are_reused() {
    let (m, snap, log) = v6_library();
    m.set("catalog.snap.v6-8", snap);
    m.set("catalog.log.v6-8", log);
    let (_, _, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert_eq!(r.kept, ["catalog.snap.v6-8", "catalog.log.v6-8"]);
    assert!(!m.files.lock().unwrap().keys().any(|k| k.ends_with("-2")));
}

/// Given a set kept before whose snapshot is this very one but whose log holds other bytes, when the library is
/// upgraded, then both files of the new set take the next name, and the set kept before is left as it was.
#[test]
fn a_set_with_the_same_snapshot_and_another_log_is_not_reused_in_part() {
    let (m, snap, log) = v6_library();
    m.set("catalog.snap.v6-8", snap.clone());
    m.set("catalog.log.v6-8", b"another log".to_vec());
    let (_, _, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert_eq!(r.kept, ["catalog.snap.v6-8-2", "catalog.log.v6-8-2"]);
    assert_eq!((m.get("catalog.snap.v6-8"), m.get("catalog.log.v6-8")), (Some(snap.clone()), Some(b"another log".to_vec())));
    assert_eq!((m.get("catalog.snap.v6-8-2"), m.get("catalog.log.v6-8-2")), (Some(snap), Some(log)));
}

/// Given a hundred sets kept before under every name the upgrade may take, when the library is opened, then it is not
/// upgraded, nothing is written and nothing is removed: an upgrade that can't keep its files is not done.
#[test]
fn an_upgrade_is_refused_when_a_hundred_kept_sets_are_in_the_way() {
    let (m, snap, log) = v6_library();
    m.set("catalog.snap.v6-8", b"earlier".to_vec());
    for copy in 2..=100 {
        m.set(&format!("catalog.snap.v6-8-{copy}"), b"earlier".to_vec());
    }
    let before = m.files.lock().unwrap().clone();
    let (_, _, r) = Journal::open(Box::new(m.clone())).unwrap();
    assert_eq!((r.upgraded_from, r.kept.len()), (None, 0));
    assert_eq!(*m.files.lock().unwrap(), before, "nothing written or removed");
    assert_eq!((m.get(SNAPSHOT), m.get(LOG)), (Some(snap), Some(log)));
}

/// Given kept files that were there before and an upgrade that is then not written (a full disk), when the library is
/// opened, then they stay: only what this open wrote is removed again.
#[test]
fn an_upgrade_that_is_not_written_removes_only_what_it_kept() {
    let (m, snap, log) = v6_library();
    m.set("catalog.snap.v6-8", snap.clone());
    m.set("catalog.log.v6-8", log.clone());
    let store = Refusing { files: m.clone(), refuse: |name| name == SNAPSHOT };
    let (_, _, r) = Journal::open(Box::new(store)).unwrap();
    assert_eq!((r.upgraded_from, r.kept.len()), (None, 0));
    assert_eq!((m.get("catalog.snap.v6-8"), m.get("catalog.log.v6-8")), (Some(snap), Some(log)), "kept before, and still there");
    assert_eq!(snapshot_version(&m), 6);

    // and a different set that was in the way, with the new one not written whole
    let (m, snap, log) = v6_library();
    m.set("catalog.snap.v6-8", b"earlier".to_vec());
    m.set("catalog.log.v6-8", b"earlier".to_vec());
    let store = Refusing { files: m.clone(), refuse: |name| name.starts_with("catalog.log.v") };
    let (_, _, r) = Journal::open(Box::new(store)).unwrap();
    assert_eq!((r.upgraded_from, r.kept.len()), (None, 0));
    assert_eq!((m.get("catalog.snap.v6-8"), m.get("catalog.log.v6-8")), (Some(b"earlier".to_vec()), Some(b"earlier".to_vec())));
    assert_eq!((m.get(SNAPSHOT), m.get(LOG)), (Some(snap), Some(log)));
    assert_eq!(m.files.lock().unwrap().keys().collect::<Vec<_>>(), [LOG, "catalog.log.v6-8", SNAPSHOT, "catalog.snap.v6-8"], "nothing half kept");
}

/// Given a store that writes a kept file and then reports a failure (a network share that dropped its answer), when an
/// older library is opened, then it is not upgraded, and the file that landed is not left behind.
#[test]
fn a_kept_file_that_landed_despite_an_error_is_removed() {
    struct Dropped(MemStore);
    impl Store for Dropped {
        fn read(&mut self, name: &str) -> std::io::Result<Option<Vec<u8>>> {
            self.0.read(name)
        }
        fn write_atomic(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
            self.0.write_atomic(name, data)?;
            if name.starts_with("catalog.log.v") {
                return Err(std::io::Error::other("the share went away"));
            }
            Ok(())
        }
        fn append(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
            self.0.append(name, data)
        }
        fn truncate(&mut self, name: &str, len: u64) -> std::io::Result<()> {
            self.0.truncate(name, len)
        }
        fn remove(&mut self, name: &str) -> std::io::Result<()> {
            self.0.remove(name)
        }
        fn describe(&self) -> String {
            "dropped".into()
        }
    }
    let (m, snap, log) = v6_library();
    let (_, c, r) = Journal::open(Box::new(Dropped(m.clone()))).unwrap();
    assert_eq!((c.photos().count(), r.upgraded_from, r.kept.len()), (3, None, 0));
    assert_eq!((m.get(SNAPSHOT), m.get(LOG)), (Some(snap), Some(log)));
    assert_eq!(m.files.lock().unwrap().keys().collect::<Vec<_>>(), [LOG, SNAPSHOT], "nothing left of the kept set");
}

/// Given a store that keeps no replaced files (the browser's), when an older library is opened, then the report says so
/// (so a damaged log set aside beside it isn't presented as half of a copy of the library as it was).
#[test]
fn the_report_says_whether_the_store_keeps_files() {
    struct Browser(MemStore);
    impl Store for Browser {
        fn read(&mut self, name: &str) -> std::io::Result<Option<Vec<u8>>> {
            self.0.read(name)
        }
        fn write_atomic(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
            self.0.write_atomic(name, data)
        }
        fn append(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
            self.0.append(name, data)
        }
        fn truncate(&mut self, name: &str, len: u64) -> std::io::Result<()> {
            self.0.truncate(name, len)
        }
        fn keeps_replaced_formats(&self) -> bool {
            false
        }
        fn describe(&self) -> String {
            "browser".into()
        }
    }
    let (m, _, _) = v6_library();
    let (_, _, r) = Journal::open(Box::new(Browser(m.clone()))).unwrap();
    assert!(!r.kept_files && r.kept.is_empty() && r.upgraded_from == Some(6), "{r:?}");
    let (m, _, _) = v6_library();
    let (_, _, r) = Journal::open(Box::new(m)).unwrap();
    assert!(r.kept_files);
}

/// A lens profile chosen by hand (#1049) is a value of `EmbeddedLens.source` that builds before format 17 can't read:
/// a library from one is upgraded (its files kept, so the older build refuses the new one as newer instead of
/// misreading it), and the chosen profile is there when the library is opened again.
#[test]
fn a_library_before_chosen_lens_profiles_is_upgraded() {
    use lightcraft_develop::{EmbeddedLens, LensSource};
    for older in [15, 16] {
        let (base, _, _) = legacy_parts();
        let m = MemStore::new();
        m.set(
            SNAPSHOT,
            format!("{{\"format\":\"lightcraft-catalog\",\"version\":{older},\"seq\":2,\"catalog\":{}}}\n", base.to_snapshot()).into_bytes(),
        );
        let (mut j, c, r) = Journal::open(Box::new(m.clone())).unwrap();
        assert_eq!(r.upgraded_from, Some(older), "v{older}");
        assert!(!r.kept.is_empty(), "v{older}: the files it was are kept");
        let id = c.photos().next().unwrap().id;
        j.append(&[Op::SetEmbeddedLens { id, lens: Some(Box::new(EmbeddedLens { source: LensSource::Chosen, ..Default::default() })) }]).unwrap();
        drop(j);
        let (_, c, _) = Journal::open(Box::new(m)).unwrap();
        assert_eq!(c.photo(id).unwrap().embedded_lens.as_ref().map(|l| l.source), Some(LensSource::Chosen), "v{older}");
    }
}

/// Given a library left at an older format because its upgrade could not be written, when a source fact is appended, then
/// it is refused below format 18 (an older build would drop it) and accepted at 18 (which records and replays it).
#[test]
fn source_facts_are_refused_only_below_format_18() {
    for (version, accepted) in [(17, false), (18, true)] {
        let (catalog, _, _) = legacy_parts();
        let id = catalog.photos().next().unwrap().id;
        let files = MemStore::new();
        files.set(SNAPSHOT, snap_at(version, &catalog, ""));
        let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
        let (mut journal, _, _) = Journal::open(Box::new(store)).unwrap();
        let fact = Op::SetSourceWb { id, wb: None, relative: None };
        assert_eq!(journal.append(&[fact]).is_ok(), accepted, "left at format {version}");
    }
}

/// Given a library left at format 21, when a smart album's text holds a film search token (`film:portra`, a constraint here
/// and plain text to a format-21 build), then the append is refused; a quoted phrase and an ordinary search are literal text
/// in both and save, whether the op sets an album's rules or adds a smart album inside a batch.
#[test]
fn film_search_tokens_wait_for_the_format_22_snapshot() {
    use crate::{Album, AlbumId, Filter};
    let (base, log, _) = legacy_parts();
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(21, &base, ""));
    files.set(LOG, log.into_bytes());
    let blocked = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, _, _) = Journal::open(Box::new(blocked)).unwrap();
    let text = |t: &str| Filter { text: t.into(), ..Default::default() };
    for (search, accepted) in [
        ("film:portra", false),
        ("rating:3 filmlens:\"smc 50\"", false),
        ("filmstoc\u{212A}:portra", false),
        ("\"film:portra\"", true),
        ("portra 400", true),
    ] {
        let set = Op::SetAlbumRules { id: AlbumId(1), rules: Box::new(text(search)) };
        let add = Op::AddAlbum { album: Album { smart: Some(Box::new(text(search))), ..Album::new(AlbumId(2), "Film") } };
        for op in [set, Op::Batch { ops: vec![add] }] {
            assert_eq!(journal.append(&[op]).is_ok(), accepted, "{search:?}");
        }
    }
}

/// LightCraft's own next formats are not ours: a number it may use tomorrow is refused untouched, not misread.
#[test]
fn numbers_between_lightcrafts_formats_and_ours_are_refused() {
    let (base, _, _) = legacy_parts();
    for version in [crate::journal::LIGHTCRAFT_VERSION + 1, 1000] {
        let files = MemStore::new();
        let bytes = snap_at(version, &base, "");
        files.set(SNAPSHOT, bytes.clone());
        let e = Journal::open(Box::new(files.clone())).err();
        assert!(matches!(e, Some(CatalogError::NewerUpstream(_))), "v{version}: {e:?}");
        let msg = e.expect("refused").to_string();
        assert!(msg.contains("newer version of LightCraft") && msg.contains("update LightCraft") && msg.contains("left unchanged"), "{msg}");
        assert_eq!(files.get(SNAPSHOT), Some(bytes));
    }
}

/// LightCraft and Teststrip do not interpret advanced text in the same way. While a v30 snapshot
/// can't be upgraded, don't log a new smart rule that an older reader would silently reinterpret.
#[test]
fn new_search_syntax_waits_for_a_teststrip_snapshot() {
    let (base, log, _) = legacy_parts();
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(crate::journal::LIGHTCRAFT_VERSION, &base, ""));
    files.set(LOG, log.into_bytes());
    let blocked = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, _, _) = Journal::open(Box::new(blocked)).unwrap();
    for (text, allowed) in [
        ("ordinary words", true),
        ("\"camra:d850\"", true),
        ("picks OR rating:4+", false),
        ("burst:2+", false),
        ("camra:d850", false),
        ("-snow", false),
    ] {
        let set = Op::SetAlbumRules { id: AlbumId(1), rules: Box::new(Filter { text: text.into(), ..Default::default() }) };
        assert_eq!(journal.append(&[set]).is_ok(), allowed, "{text}");
    }
}

/// Confirmed names are persisted only after upgrading an older snapshot; a
/// failed upgrade must not append a record an older Teststrip silently ignores.
#[test]
fn imported_people_require_format_1002_before_appending() {
    let (base, _, _) = legacy_parts();
    let id = base.photos().next().unwrap().id;
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(1001, &base, ""));
    let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, catalog, _) = Journal::open(Box::new(store)).unwrap();
    let mut meta = catalog.photo(id).unwrap().meta.clone();
    meta.confirmed_people.push(crate::ConfirmedPerson { name: "Ada".into(), source_id: "old-ada".into() });
    let op = Op::SetMeta { id, meta: Box::new(meta) };
    assert!(journal.append(std::slice::from_ref(&op)).is_err());
    let rated = Op::SetRating { id, rating: 4 };
    assert!(journal.append(&[rated]).is_ok());
    drop(journal);
    let (mut journal, catalog, report) = Journal::open(Box::new(files.clone())).unwrap();
    assert_eq!((report.upgraded_from, report.replayed), (Some(1001), 1));
    assert_eq!(snapshot_version(&files), u64::from(VERSION));
    assert!(catalog.photo(id).unwrap().meta.confirmed_people.is_empty());
    journal.append(&[op]).unwrap();
    drop(journal);
    let (_, catalog, _) = Journal::open(Box::new(files)).unwrap();
    let photo = catalog.photo(id).unwrap();
    assert_eq!(photo.rating, 4);
    assert_eq!(photo.meta.confirmed_people, vec![crate::ConfirmedPerson { name: "Ada".into(), source_id: "old-ada".into() }]);
}

/// A library with a failed v1002 -> v1003 snapshot upgrade may still save ordinary
/// edits, but cannot append a transaction carrying an outbox op until the new
/// snapshot format is durable. An old build must not lose the pending intent.
#[test]
fn xmp_intents_require_format_1003_before_appending() {
    let (base, _, _) = legacy_parts();
    let id = base.photos().next().unwrap().id;
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(1002, &base, ""));
    let blocked = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, catalog, report) = Journal::open(Box::new(blocked)).unwrap();
    assert!(report.upgraded_from.is_none());
    let intent = catalog.queue_xmp(id).unwrap();
    let atomic = Op::Batch { ops: vec![Op::SetRating { id, rating: 3 }, intent] };
    assert!(journal.append(std::slice::from_ref(&atomic)).is_err());
    journal.append(&[Op::SetRating { id, rating: 4 }]).unwrap();
    drop(journal);
    let (mut journal, catalog, report) = Journal::open(Box::new(files.clone())).unwrap();
    assert_eq!((report.upgraded_from, report.replayed), (Some(1002), 1));
    assert_eq!(catalog.photo(id).unwrap().rating, 4);
    assert_eq!(catalog.xmp_pending(id), None);
    journal.append(&[atomic]).unwrap();
    drop(journal);
    let (_, catalog, _) = Journal::open(Box::new(files)).unwrap();
    assert_eq!(catalog.photo(id).unwrap().rating, 3);
    assert_eq!(catalog.xmp_pending(id), Some(1));
}

#[test]
fn managed_copy_publication_requires_durable_format_1004_before_appending() {
    let (base, _, _) = legacy_parts();
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(1003, &base, ""));
    let blocked = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, mut catalog, report) = Journal::open(Box::new(blocked)).unwrap();
    assert!(report.upgraded_from.is_none());
    assert!(!journal.managed_copy_format_ready());
    assert!(catalog.photos().all(|p| p.managed_copy.is_none()));
    let id = catalog.alloc_photo_id();
    let path = "/fixture/Originals/new.jpg";
    let mut photo = crate::Photo::new(id, crate::Source::File { path: path.into() }, "new.jpg", "JPEG", 10, 10, "fixture");
    let instant = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(100);
    let identity = crate::ManagedCopyIdentity { dev: 1, ino: 2, born: instant };
    let proof = crate::ManagedCopyPublication {
        path: path.into(),
        library: "/fixture".into(),
        library_id: identity.clone(),
        parent_id: identity.clone(),
        file_id: identity,
        length: 123,
        modified: instant,
        ctime: (100, 0),
    };
    photo.managed_copy = Some(Box::new(proof.clone()));
    let op = Op::AddPhoto { photo: Box::new(photo) };
    assert!(journal.needs_snapshot_for(std::slice::from_ref(&op)));
    assert!(journal.append(std::slice::from_ref(&op)).is_err());
    assert_eq!(snapshot_version(&files), 1003);
    drop(journal);
    let (mut journal, _, report) = Journal::open(Box::new(files.clone())).unwrap();
    assert_eq!(report.upgraded_from, Some(1003));
    assert!(journal.managed_copy_format_ready());
    assert_eq!(snapshot_version(&files), u64::from(VERSION));
    journal.append(&[op]).unwrap();
    drop(journal);
    let (_, catalog, _) = Journal::open(Box::new(files)).unwrap();
    assert_eq!(catalog.photo(id).unwrap().managed_copy.as_deref(), Some(&proof));
}

/// A v1004 stored timestamp (including an exact mtime coincidence) has no
/// durable provenance. A deferred upgrade must not append either an unknown
/// operation or a new serialized field an older reader would drop.
#[test]
fn capture_evidence_waits_for_1005_and_legacy_dates_are_not_guessed() {
    let (mut base, _, _) = legacy_parts();
    let id = base.photos().next().unwrap().id;
    let old = Some("2026-01-14T05:58:48+00:00".to_string());
    base.apply(Op::SetCaptured { id, captured: old.clone() }).unwrap();
    // Even an ordinary recorded file modification fact conveys no capture
    // evidence for a catalog created before the provenance field existed.
    base.apply(Op::SetFileFacts { id, modified: Some(1_768_370_328_000), quick_hash: None, content_hash: None }).unwrap();
    let store = MemStore::new();
    store.set(SNAPSHOT, snap_at(1004, &base, ""));
    let blocked = Refusing { files: store.clone(), refuse: |name| name == SNAPSHOT };
    let (mut journal, mut catalog, report) = Journal::open(Box::new(blocked)).unwrap();
    assert!(report.upgraded_from.is_none());
    assert_eq!(catalog.photo(id).unwrap().capture_provenance, CaptureProvenance::Unknown);
    assert_eq!(catalog.photo(id).unwrap().captured, old);
    let evidence = Op::SetCaptureProvenance { id, captured: old.clone(), provenance: CaptureProvenance::FileModified };
    let mut added = Photo::new(catalog.alloc_photo_id(), Source::File { path: "/authored/new.jpg".into() }, "new.jpg", "JPEG", 48, 32, "2026-01-14");
    added.captured = old.clone();
    added.capture_provenance = CaptureProvenance::FileModified;
    let added_id = added.id;
    let add = Op::AddPhoto { photo: Box::new(added) };
    assert!(journal.needs_snapshot_for(std::slice::from_ref(&evidence)));
    assert!(journal.needs_snapshot_for(&[Op::Batch { ops: vec![add.clone()] }]));
    assert!(journal.append(std::slice::from_ref(&evidence)).is_err());
    assert!(journal.append(std::slice::from_ref(&add)).is_err());
    assert_eq!(snapshot_version(&store), 1004);
    // A regular older-compatible op is still writable with the upgrade deferred.
    journal.append(&[Op::SetRating { id, rating: 3 }]).unwrap();
    drop(journal);
    let (mut journal, catalog, report) = Journal::open(Box::new(store.clone())).unwrap();
    assert_eq!(report.upgraded_from, Some(1004));
    assert_eq!(snapshot_version(&store), u64::from(VERSION));
    assert_eq!(catalog.photo(id).unwrap().capture_provenance, CaptureProvenance::Unknown);
    assert_eq!(catalog.photo(id).unwrap().rating, 3);
    journal.append(&[evidence, add]).unwrap();
    drop(journal);
    let (_, catalog, _) = Journal::open(Box::new(store)).unwrap();
    for id in [id, added_id] {
        assert_eq!(catalog.photo(id).unwrap().captured, old);
        assert_eq!(catalog.photo(id).unwrap().capture_provenance, CaptureProvenance::FileModified);
    }
}

#[test]
fn capture_provenance_change_and_undo_are_exact_and_stale_evidence_is_refused() {
    let (mut c, _, _) = legacy_parts();
    let id = c.photos().next().unwrap().id;
    let old = Some("2026-01-14T05:58:48".to_string());
    let new = Some("2026-01-14T06:00:00".to_string());
    c.apply(Op::capture_with_provenance(id, old.clone(), CaptureProvenance::FileModified)).unwrap();
    let before = c.to_snapshot();
    let undo = c.apply(Op::capture_with_provenance(id, new.clone(), CaptureProvenance::UserDeclared)).unwrap();
    assert_eq!(c.photo(id).unwrap().captured, new);
    assert_eq!(c.photo(id).unwrap().capture_provenance, CaptureProvenance::UserDeclared);
    let redo = c.apply(undo).unwrap();
    assert_eq!(c.to_snapshot(), before, "date and provenance restore together");
    c.apply(redo).unwrap();
    assert_eq!(c.photo(id).unwrap().captured, new);
    assert_eq!(c.photo(id).unwrap().capture_provenance, CaptureProvenance::UserDeclared);

    let revision = c.revision;
    assert!(c.apply(Op::SetCaptureProvenance { id, captured: old.clone(), provenance: CaptureProvenance::FileModified }).is_err());
    assert_eq!(c.revision, revision);
    assert_eq!(c.photo(id).unwrap().capture_provenance, CaptureProvenance::UserDeclared);

    // The older operation's exact behavior stays representable: it cannot
    // assert capture evidence for a new date, and undo restores old evidence.
    let undo = c.apply(Op::SetCaptured { id, captured: old.clone() }).unwrap();
    assert_eq!(c.photo(id).unwrap().capture_provenance, CaptureProvenance::Unknown);
    c.apply(undo).unwrap();
    assert_eq!(c.photo(id).unwrap().captured, new);
    assert_eq!(c.photo(id).unwrap().capture_provenance, CaptureProvenance::UserDeclared);
}

fn receipt_fixture(c: &Catalog, seq: u64) -> (PhotoId, Op) {
    use crate::cull_receipt::{CullReceipt, Decision, PhysicalMark};
    let id = c.photos().next().unwrap().id;
    let r = CullReceipt {
        version: 1,
        decision_sequence: seq,
        run_serial: 1,
        partition_epoch: 1,
        decision: Decision::Pick,
        chosen: id,
        stop: 0,
        scope: lightcraft_cull::run::Scope::All,
        kind: lightcraft_cull::stops::Why::Single,
        leads: vec![id],
        left_out: vec![],
        outside_run: vec![],
        marks: vec![PhysicalMark { lead: id, id, before: Flag::None, after: Flag::Pick }],
        pairs_linked: c.settings().pairs,
        stack_gap_ms: c.settings().stack_gap_ms,
    };
    (id, Op::Batch { ops: vec![Op::SetFlag { id, flag: Flag::Pick }, Op::SetCullReceipt { receipt: Some(Box::new(r)) }] })
}

#[test]
fn cull_receipt_migration_and_replay_exact() {
    let (base, _, _) = legacy_parts();
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(1005, &base, ""));
    use std::sync::atomic::{AtomicBool, Ordering};
    static BLOCK: AtomicBool = AtomicBool::new(true);
    BLOCK.store(true, Ordering::SeqCst);
    let blocked = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT && BLOCK.load(Ordering::SeqCst) };
    let (mut journal, mut c, _) = Journal::open(Box::new(blocked)).unwrap();
    assert!(c.last_cull_receipt().is_none());
    assert!(c.cull_receipt_clear_op().is_none());
    let (id, record) = receipt_fixture(&c, journal.seq() + 1);
    let clear = Op::SetCullReceipt { receipt: None };
    assert!(journal.needs_snapshot_for(std::slice::from_ref(&clear)));
    assert!(journal.needs_snapshot_for(std::slice::from_ref(&record)));
    assert!(journal.append(std::slice::from_ref(&record)).is_err());
    assert!(journal.append(&[clear]).is_err());
    assert!(c.apply_new(record.clone()).is_err());
    assert_eq!(c.photo(id).unwrap().flag, Flag::None);
    // Unblock the same journal still behind 1005. Its first new-format
    // transaction is in the actual upgrade snapshot, not a separate append.
    BLOCK.store(false, Ordering::SeqCst);
    let mut j = journal;
    let inverse = c.apply_cull_decision(record, j.seq() + 1).unwrap();
    assert_eq!(c.photo(id).unwrap().flag, Flag::Pick);
    assert!(c.last_cull_receipt().is_some());
    j.snapshot_with_unlogged(&c, 1).unwrap();
    drop(j);
    assert_eq!(snapshot_version(&files), u64::from(VERSION));
    let (mut j, mut c, _) = Journal::open(Box::new(files.clone())).unwrap();
    assert_eq!(c.last_cull_receipt().unwrap().decision_sequence, j.seq());
    assert_eq!(c.photo(id).unwrap().flag, Flag::Pick);
    c.apply(inverse.clone()).unwrap();
    assert_eq!(c.photo(id).unwrap().flag, Flag::None);
    assert!(c.last_cull_receipt().is_none());
    j.append(&[inverse]).unwrap();
    drop(j);
    let (_, c, _) = Journal::open(Box::new(files)).unwrap();
    assert!(c.last_cull_receipt().is_none());
    assert_eq!(c.photo(id).unwrap().flag, Flag::None);
}

#[test]
fn cull_receipt_nested_invalidation_and_rolled_back_edit() {
    let (mut c, _, _) = legacy_parts();
    let (id, record) = receipt_fixture(&c, 3);
    c.apply_cull_decision(record.clone(), 3).unwrap();
    let saved = c.last_cull_receipt().cloned();
    // Invalid nested user injection refused before any flag change.
    assert!(c.apply_new(Op::Batch { ops: vec![Op::SetRating { id, rating: 3 }, record] }).is_err());
    assert_eq!(c.photo(id).unwrap().rating, 0);
    assert_eq!(c.last_cull_receipt(), saved.as_ref());
    // A successful rollback must not retire the old authority.
    let failed = Op::Batch { ops: vec![Op::SetRating { id, rating: 4 }, Op::SetFlag { id: PhotoId(99999), flag: Flag::Reject }] };
    assert!(c.apply(failed).is_err());
    assert_eq!(c.last_cull_receipt(), saved.as_ref());
    assert_eq!(c.photo(id).unwrap().rating, 0);
    c.apply(Op::Batch { ops: vec![Op::Batch { ops: vec![Op::SetRating { id, rating: 4 }] }] }).unwrap();
    assert!(c.last_cull_receipt().is_none());
}

#[test]
fn cull_receipt_requires_exact_transaction_and_sequence() {
    let (base, _, _) = legacy_parts();
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(VERSION, &base, ""));
    let (mut j, mut c, _) = Journal::open(Box::new(files.clone())).unwrap();
    let (id, mut record) = receipt_fixture(&c, j.seq() + 1);
    let Op::Batch { ops } = &mut record else { panic!("fixture") };
    let receipt = ops.pop().unwrap();
    assert!(j.append(std::slice::from_ref(&receipt)).is_err());
    assert!(c.apply_cull_decision(Op::Batch { ops: vec![Op::SetFlag { id, flag: Flag::Reject }, receipt.clone()] }, j.seq() + 1).is_err());
    assert_eq!(c.photo(id).unwrap().flag, Flag::None);
    ops.push(receipt);
    c.apply_cull_decision(record.clone(), j.seq() + 1).unwrap();
    j.append(std::slice::from_ref(&record)).unwrap();
    assert!(j.append(&[record]).is_err()); // reused decision seq
    drop(j);
    let (_, c, _) = Journal::open(Box::new(files)).unwrap();
    assert_eq!(c.photo(id).unwrap().flag, Flag::Pick);
    assert!(c.last_cull_receipt().is_some());
}

#[test]
fn cull_receipt_partly_applied_replay_retires_authority() {
    let (mut c, _, _) = legacy_parts();
    let ids: Vec<_> = c.photos().map(|p| p.id).collect();
    let stack = c.alloc_stack_id();
    c.apply(Op::AddStack { stack: Stack { id: stack, photos: ids.clone(), collapsed: false } }).unwrap();
    let (_, record) = receipt_fixture(&c, 4);
    c.apply_cull_decision(record, 4).unwrap();
    let start = c.clone();
    // Exact existing catalog partial-rollback mechanism, not a mocked error:
    // removing a photo then its stack makes stack rollback fail before photo rollback.
    let torn = Op::Batch { ops: vec![Op::RemovePhoto { id: ids[0] }, Op::RemoveStack { id: stack }, Op::SetRating { id: PhotoId(9999), rating: 1 }] };
    assert!(matches!(c.apply(torn.clone()), Err(CatalogError::PartlyApplied { .. })));
    assert!(c.last_cull_receipt().is_none());
    let mut replayed = start;
    assert_eq!(replayed.replay(&Catalog::op_to_log_line(&torn)).unwrap(), 1);
    assert!(replayed.last_cull_receipt().is_none());
    assert_eq!(replayed.to_snapshot(), c.to_snapshot());
}

#[test]
fn cull_receipt_background_ack_and_bounds() {
    let (mut c, _, _) = legacy_parts();
    let (id, record) = receipt_fixture(&c, 3);
    c.apply_cull_decision(record, 3).unwrap();
    let receipt = c.last_cull_receipt().cloned().unwrap();
    c.apply(Op::Batch {
        ops: vec![
            Op::SetAnalysis { id, analysis: Some(Analysis::default()) },
            Op::SetXmpIntent { id, expected: None, value: Some(XmpIntent { version: 1, pending: true }) },
        ],
    })
    .unwrap();
    assert_eq!(c.last_cull_receipt(), Some(&receipt));
    c.apply(Op::SetXmpIntent { id, expected: Some(XmpIntent { version: 1, pending: true }), value: Some(XmpIntent { version: 1, pending: false }) })
        .unwrap();
    assert_eq!(c.last_cull_receipt(), Some(&receipt));
    let mut oversized = serde_json::to_value(&receipt).unwrap();
    oversized["leads"] = serde_json::json!(vec![id; 257]);
    assert!(serde_json::from_value::<crate::cull_receipt::CullReceipt>(oversized).is_err());
    let mut malformed = receipt;
    malformed.marks.push(malformed.marks[0]);
    assert!(malformed.validate().is_err());
}

#[test]
fn cull_receipt_crc_valid_bad_authority_refuses_before_replay() {
    let (base, _, _) = legacy_parts();
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(VERSION, &base, ""));
    let (_, record) = receipt_fixture(&base, 4); // actual record sequence 3
    let log = format!("{}\n", encode_record(3, &record));
    files.set(LOG, log.into_bytes());
    assert!(Journal::open(Box::new(files)).is_err());
}

#[test]
fn cull_receipt_segment_tables_and_restore_retirement() {
    let (base, _, _) = legacy_parts();
    let files = MemStore { folders: true, ..Default::default() };
    files.set(SNAPSHOT, snap_at(VERSION, &base, ""));
    let open = || {
        Journal::open_with(Box::new(files.clone()), SnapshotPolicy { inline_settings: 0, ..Default::default() }, &std::sync::Arc::default(), || {
            Err(CatalogError::Invalid("no old settings".into()))
        })
        .unwrap()
    };
    let (mut j, mut c, _) = open();
    let (id, record) = receipt_fixture(&c, j.seq() + 1);
    c.apply_cull_decision(record.clone(), j.seq() + 1).unwrap();
    j.append(&[record]).unwrap();
    j.snapshot(&c).unwrap();
    drop(j);
    // Force the same segmented snapshot policy after reopen.
    let (mut j, c, _) = open();
    assert!(c.last_cull_receipt().is_some());
    assert_eq!(c.photo(id).unwrap().flag, Flag::Pick);
    let restored = j.restore_catalog(&c, c.clone()).unwrap();
    assert!(restored.last_cull_receipt().is_none());
    drop(j);
    let (_, c, _) = open();
    assert!(c.last_cull_receipt().is_none());
    assert_eq!(c.photo(id).unwrap().flag, Flag::Pick);
}

#[test]
fn cull_receipt_cannot_be_fabricated_by_generic_apply_or_unnumbered_replay() {
    let (mut c, _, _) = legacy_parts();
    let (id, record) = receipt_fixture(&c, 3);
    let Op::Batch { ops } = &record else { panic!("fixture") };
    let standalone = ops.last().unwrap().clone();
    assert!(c.replay(&Catalog::op_to_log_line(&record)).is_err());
    assert!(c.apply(record.clone()).is_err());
    assert_eq!(c.photo(id).unwrap().flag, Flag::None);
    assert!(c.last_cull_receipt().is_none());
    // Even a matching current poststate cannot prove the actual old mark.
    c.apply(Op::SetFlag { id, flag: Flag::Pick }).unwrap();
    assert!(c.apply(standalone.clone()).is_err());
    assert!(c.apply_cull_decision(standalone, 3).is_err());
    assert!(c.last_cull_receipt().is_none());
    // Nor may a fabricated terminal receipt be combined with incomplete
    // flags or after-state-only ops.
    assert!(c.apply_cull_decision(record, 3).is_err());
    assert!(c.last_cull_receipt().is_none());
}

#[test]
fn cull_receipt_fabrication_cannot_cross_first_upgrade_snapshot() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static BLOCK: AtomicBool = AtomicBool::new(true);
    BLOCK.store(true, Ordering::SeqCst);
    let (base, _, _) = legacy_parts();
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(1005, &base, ""));
    let store = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT && BLOCK.load(Ordering::SeqCst) };
    let (mut j, mut c, _) = Journal::open(Box::new(store)).unwrap();
    let (id, record) = receipt_fixture(&c, j.seq() + 1);
    let Op::Batch { ops } = record else { panic!("fixture") };
    c.apply(Op::SetFlag { id, flag: Flag::Pick }).unwrap();
    assert!(c.apply(ops.last().unwrap().clone()).is_err());
    BLOCK.store(false, Ordering::SeqCst);
    j.snapshot_with_unlogged(&c, 1).unwrap();
    drop(j);
    let (_, c, _) = Journal::open(Box::new(files)).unwrap();
    assert_eq!(c.photo(id).unwrap().flag, Flag::Pick);
    assert!(c.last_cull_receipt().is_none());
}

#[test]
fn cull_receipt_scope_order_and_action_must_be_coherent() {
    use crate::cull_receipt::{Decision, PhysicalMark};
    use lightcraft_cull::stops::Why;
    let (c, _, _) = legacy_parts();
    let ids: Vec<_> = c.photos().map(|p| p.id).collect();
    let (id, record) = receipt_fixture(&c, 3);
    let other = ids[1];
    let Op::Batch { ops } = record else { panic!("fixture") };
    let Op::SetCullReceipt { receipt: Some(mut receipt) } = ops.last().unwrap().clone() else { panic!("fixture") };
    receipt.kind = Why::Burst;
    // Full ordered stop includes the protected in-run sibling.
    receipt.leads = vec![other, id];
    receipt.left_out = vec![other];
    receipt.marks.push(PhysicalMark { lead: other, id: other, before: Flag::None, after: Flag::None });
    assert!(receipt.validate().is_ok());
    let mut corrupt = receipt.clone();
    corrupt.left_out = vec![PhotoId(999)];
    assert!(corrupt.validate().is_err());
    let mut corrupt = receipt.clone();
    corrupt.outside_run = vec![other];
    assert!(corrupt.validate().is_err());
    let mut corrupt = receipt.clone();
    corrupt.left_out = vec![other, other];
    assert!(corrupt.validate().is_err());
    let mut corrupt = receipt.clone();
    corrupt.chosen = PhotoId(999);
    assert!(corrupt.validate().is_err());
    let mut corrupt = receipt.clone();
    corrupt.decision = Decision::Reject;
    assert!(corrupt.validate().is_err());
    let mut corrupt = receipt.clone();
    corrupt.marks[1].after = Flag::Reject;
    assert!(corrupt.validate().is_err());
    receipt.left_out.clear();
    receipt.leads = vec![id];
    receipt.outside_run = vec![other];
    assert!(receipt.validate().is_ok());
    receipt.marks[1].after = Flag::Reject;
    assert!(receipt.validate().is_err());
}

#[test]
fn cull_receipt_damage_retires_but_torn_final_append_keeps_prior_authority() {
    let (base, _, _) = legacy_parts();
    let (id, record) = receipt_fixture(&base, 3);
    let prefix = format!("{}\n", encode_record(3, &record));
    let gap = format!("{}\n", encode_record(5, &Op::SetRating { id, rating: 4 }));
    for (tail, damaged) in [
        ("{\"seq\":4,\"crc\":".to_string(), false),
        (gap.clone(), true), // complete CRC-valid final gap is not torn append
        (format!("bad incomplete middle\n{gap}"), true),
    ] {
        let files = MemStore::new();
        files.set(SNAPSHOT, snap_at(VERSION, &base, ""));
        files.set(LOG, format!("{prefix}{tail}").into_bytes());
        let (_, c, report) = Journal::open(Box::new(files.clone())).unwrap();
        assert_eq!(report.damaged.is_some(), damaged);
        assert_eq!(c.photo(id).unwrap().flag, Flag::Pick);
        assert_eq!(c.last_cull_receipt().is_none(), damaged);
        let (_, c, _) = Journal::open(Box::new(files)).unwrap();
        assert_eq!(c.last_cull_receipt().is_none(), damaged);
    }
}

#[test]
fn cull_receipt_wrong_xmp_rolls_back_and_refuses_numbered_open() {
    let (mut c, _, _) = legacy_parts();
    let base = c.clone();
    let (id, mut record) = receipt_fixture(&c, 3);
    let Op::Batch { ops } = &mut record else { panic!("fixture") };
    // Existing stale queue CAS fails after valid flag op (not an obsolete
    // acknowledgment no-op). Batch must roll back before minting authority.
    ops.insert(
        1,
        Op::SetXmpIntent { id, expected: Some(XmpIntent { version: 9, pending: false }), value: Some(XmpIntent { version: 10, pending: true }) },
    );
    assert!(c.apply_cull_decision(record.clone(), 3).is_err());
    assert_eq!(c.photo(id).unwrap().flag, Flag::None);
    assert!(c.last_cull_receipt().is_none());
    let files = MemStore::new();
    files.set(SNAPSHOT, snap_at(VERSION, &base, ""));
    files.set(LOG, format!("{}\n", encode_record(3, &record)).into_bytes());
    assert!(Journal::open(Box::new(files)).is_err());
}

#[test]
fn cull_receipt_pending_sequence_cannot_cross_background_segment_snapshot() {
    let (base, _, _) = legacy_parts();
    let files = MemStore { folders: true, background: true, ..Default::default() };
    files.set(SNAPSHOT, snap_at(VERSION, &base, ""));
    let open = || {
        Journal::open_with(Box::new(files.clone()), SnapshotPolicy { inline_settings: 0, ..Default::default() }, &std::sync::Arc::default(), || {
            Err(CatalogError::Invalid("no old settings".into()))
        })
        .unwrap()
    };
    let (mut j, mut c, _) = open();
    let (id, record) = receipt_fixture(&c, j.seq() + 1);
    c.apply_cull_decision(record.clone(), j.seq() + 1).unwrap();
    assert!(j.snapshot_in_background(&c).is_err());
    assert!(j.snapshot(&c).is_err());
    j.append(&[record]).unwrap();
    j.snapshot_in_background(&c).unwrap();
    assert!(j.snapshot_running());
    j.wait().unwrap();
    drop(j);
    let (mut j, mut c, _) = open();
    assert_eq!(c.photo(id).unwrap().flag, Flag::Pick);
    assert!(c.last_cull_receipt().is_some());
    let clear = c.cull_receipt_clear_op().unwrap();
    c.apply(clear.clone()).unwrap();
    j.append(&[clear]).unwrap();
    j.snapshot_in_background(&c).unwrap();
    assert!(j.snapshot_running());
    j.wait().unwrap();
    drop(j);
    let (_, c, _) = open();
    assert_eq!(c.photo(id).unwrap().flag, Flag::Pick);
    assert!(c.last_cull_receipt().is_none());
}

#[test]
fn cull_receipt_combined_xmp_inverse_is_flags_only() {
    let (mut c, _, _) = legacy_parts();
    let (id, mut record) = receipt_fixture(&c, 3);
    let Op::Batch { ops } = &mut record else { panic!("fixture") };
    ops.insert(1, Op::SetXmpIntent { id, expected: None, value: Some(XmpIntent { version: 1, pending: true }) });
    let inverse = c.apply_cull_decision(record, 3).unwrap();
    assert_eq!(c.photo(id).unwrap().flag, Flag::Pick);
    assert_eq!(c.xmp_pending(id), Some(1));
    c.apply(inverse).unwrap();
    assert_eq!(c.photo(id).unwrap().flag, Flag::None);
    assert_eq!(c.xmp_pending(id), Some(1)); // generic marks inverse did not rewind generation
    assert!(c.last_cull_receipt().is_none());
}

#[test]
fn cull_receipt_actual_pair_membership_and_mixed_marks_are_exact() {
    use crate::cull_receipt::{CullReceipt, Decision, PhysicalMark};
    let mut c = Catalog::new();
    let mut settings = *c.settings();
    settings.pairs = true;
    c.apply(Op::SetLibrarySettings { settings }).unwrap();
    let mut ids = Vec::new();
    for (name, kind) in [("a.NEF", MediaKind::Raw), ("a.JPG", MediaKind::Image), ("b.JPG", MediaKind::Image)] {
        let id = c.alloc_photo_id();
        let mut p = Photo::new(
            id,
            Source::File { path: format!("/authored/{name}") },
            name,
            if kind == MediaKind::Raw { "NEF" } else { "JPEG" },
            48,
            32,
            "2026-01-01",
        );
        p.kind = kind;
        p.captured = Some("2026-01-01T10:00:00".into());
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        ids.push(id);
    }
    let [raw, jpeg, other] = ids.as_slice() else { panic!("fixture") };
    assert_eq!(c.shown_for(*jpeg), *raw);
    assert_eq!(c.companions(*raw), &[*jpeg]);
    c.apply(Op::SetFlag { id: *jpeg, flag: Flag::Reject }).unwrap();
    let receipt = CullReceipt {
        version: 1,
        decision_sequence: 6,
        run_serial: 1,
        partition_epoch: 1,
        decision: Decision::Pick,
        chosen: *raw,
        stop: 0,
        scope: lightcraft_cull::run::Scope::All,
        kind: lightcraft_cull::stops::Why::Single,
        leads: vec![*raw],
        left_out: vec![],
        outside_run: vec![],
        marks: vec![
            PhysicalMark { lead: *raw, id: *raw, before: Flag::None, after: Flag::Pick },
            PhysicalMark { lead: *raw, id: *jpeg, before: Flag::Reject, after: Flag::Pick },
        ],
        pairs_linked: settings.pairs,
        stack_gap_ms: settings.stack_gap_ms,
    };
    let batch = |r: CullReceipt| Op::Batch {
        ops: r
            .marks
            .iter()
            .filter(|m| m.before != m.after)
            .map(|m| Op::SetFlag { id: m.id, flag: m.after })
            .chain(std::iter::once(Op::SetCullReceipt { receipt: Some(Box::new(r.clone())) }))
            .collect(),
    };
    let mut incomplete = receipt.clone();
    incomplete.marks.pop();
    assert!(c.apply_cull_decision(batch(incomplete), 6).is_err());
    // Complete actual pair membership and matching current flags are not
    // enough: a linked explicit Pick must also mark the companion.
    let mut partial_linked = receipt.clone();
    partial_linked.marks[1].after = Flag::Reject;
    assert!(c.apply_cull_decision(batch(partial_linked), 6).is_err());
    assert_eq!([c.photo(*raw).unwrap().flag, c.photo(*jpeg).unwrap().flag], [Flag::None, Flag::Reject]);
    assert!(c.last_cull_receipt().is_none());
    let mut forged = receipt.clone();
    forged.marks[1].id = *other;
    forged.marks[1].before = Flag::None;
    assert!(c.apply_cull_decision(batch(forged), 6).is_err());
    let inverse = c.apply_cull_decision(batch(receipt), 6).unwrap();
    assert_eq!([c.photo(*raw).unwrap().flag, c.photo(*jpeg).unwrap().flag, c.photo(*other).unwrap().flag], [Flag::Pick, Flag::Pick, Flag::None]);
    c.apply(inverse).unwrap();
    assert_eq!([c.photo(*raw).unwrap().flag, c.photo(*jpeg).unwrap().flag, c.photo(*other).unwrap().flag], [Flag::None, Flag::Reject, Flag::None]);
}

#[test]
fn cull_receipt_implicit_peers_obey_exact_linked_and_bracket_policy() {
    use crate::cull_receipt::{CullReceipt, Decision, PhysicalMark};
    use lightcraft_cull::stops::Why;
    // linked, bracket, companion before, companion after, expected success
    let cases = [
        (true, false, Flag::None, Flag::Reject, true),
        (true, false, Flag::None, Flag::None, false),
        (true, false, Flag::Reject, Flag::Reject, false),
        (false, false, Flag::None, Flag::None, false),
        (false, true, Flag::None, Flag::None, true),
        (false, true, Flag::Reject, Flag::Reject, false),
        (true, true, Flag::None, Flag::Pick, true),
        (true, true, Flag::None, Flag::None, false),
        (true, true, Flag::Pick, Flag::Pick, false),
    ];
    for (linked, bracket, companion_before, companion_after, allowed) in cases {
        let mut c = Catalog::new();
        let mut settings = *c.settings();
        settings.pairs = linked;
        c.apply(Op::SetLibrarySettings { settings }).unwrap();
        let mut ids = Vec::new();
        for (name, kind) in [("a.NEF", MediaKind::Raw), ("a.JPG", MediaKind::Image), ("b.JPG", MediaKind::Image)] {
            let id = c.alloc_photo_id();
            let mut p = Photo::new(
                id,
                Source::File { path: format!("/authored/{name}") },
                name,
                if kind == MediaKind::Raw { "NEF" } else { "JPEG" },
                48,
                32,
                "2026-01-01",
            );
            p.kind = kind;
            p.captured = Some("2026-01-01T10:00:00".into());
            c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
            ids.push(id);
        }
        let [raw, jpeg, chosen] = ids.as_slice() else { panic!("fixture") };
        assert_eq!(c.shown_for(*jpeg), *raw);
        assert_eq!(c.companions(*raw), &[*jpeg]);
        c.apply(Op::SetFlag { id: *jpeg, flag: companion_before }).unwrap();
        let peer_after = if bracket { Flag::Pick } else { Flag::Reject };
        let receipt = CullReceipt {
            version: 1,
            decision_sequence: 6,
            run_serial: 1,
            partition_epoch: 1,
            decision: Decision::Keep,
            chosen: *chosen,
            stop: 0,
            scope: lightcraft_cull::run::Scope::All,
            kind: if bracket { Why::Bracket } else { Why::Burst },
            leads: vec![*raw, *chosen],
            left_out: vec![],
            outside_run: vec![],
            marks: vec![
                PhysicalMark { lead: *raw, id: *raw, before: Flag::None, after: peer_after },
                PhysicalMark { lead: *raw, id: *jpeg, before: companion_before, after: companion_after },
                PhysicalMark { lead: *chosen, id: *chosen, before: Flag::None, after: Flag::Pick },
            ],
            pairs_linked: settings.pairs,
            stack_gap_ms: settings.stack_gap_ms,
        };
        let mut ops: Vec<_> = receipt.marks.iter().filter(|m| m.before != m.after).map(|m| Op::SetFlag { id: m.id, flag: m.after }).collect();
        ops.push(Op::SetCullReceipt { receipt: Some(Box::new(receipt)) });
        let result = c.apply_cull_decision(Op::Batch { ops }, 6);
        assert_eq!(result.is_ok(), allowed, "linked={linked}, bracket={bracket}, before={companion_before:?}, after={companion_after:?}");
        if let Ok(inverse) = result {
            assert!(c.last_cull_receipt().is_some());
            assert_eq!(
                [c.photo(*raw).unwrap().flag, c.photo(*jpeg).unwrap().flag, c.photo(*chosen).unwrap().flag],
                [peer_after, companion_after, Flag::Pick]
            );
            c.apply(inverse).unwrap();
        }
        assert_eq!(
            [c.photo(*raw).unwrap().flag, c.photo(*jpeg).unwrap().flag, c.photo(*chosen).unwrap().flag],
            [Flag::None, companion_before, Flag::None]
        );
        assert!(c.last_cull_receipt().is_none());
    }
}

#[test]
fn lightroom_identity_requires_version_1008_for_snapshots_and_numbered_nested_ops() {
    use crate::lightroom_identity::LightroomStage;
    let ready = Catalog::new_ephemeral();
    let m = MemStore::new();
    m.set(SNAPSHOT, snap_at(1007, &ready, ""));
    let err = Journal::open(Box::new(m)).err().expect("v1007 must not name Lightroom identity").to_string();
    assert!(err.contains("Lightroom identity") && err.contains("1008"), "{err}");

    let legacy = Catalog::new();
    let m = MemStore::new();
    m.set(SNAPSHOT, snap_at(1007, &legacy, ""));
    let mut stage = LightroomStage::new(ready.lightroom_identity(), 0).unwrap();
    stage.set_photo("source-a-image-1".into(), 1).unwrap();
    let delta = stage.finish(false).unwrap().delta.unwrap();
    let op = Op::Batch { ops: vec![Op::Batch { ops: vec![Op::LightroomIdentityDelta { delta, reverse: false }] }] };
    m.set(LOG, format!("{}\n", encode_record(3, &op)).into_bytes());
    let err = Journal::open(Box::new(m)).err().expect("v1007 must not replay nested Lightroom identity").to_string();
    assert!(err.contains("Lightroom identity") && err.contains("1008"), "{err}");
}

#[test]
fn lightroom_identity_snapshot_and_replay_preserve_selected_historical_authority() {
    use crate::lightroom_identity::{LightroomIdentity, LightroomStage};
    let files = MemStore { folders: true, ..Default::default() };
    let open = || {
        Journal::open_with(Box::new(files.clone()), SnapshotPolicy { inline_settings: 0, ..Default::default() }, &std::sync::Arc::default(), || {
            Err(CatalogError::Invalid("no old settings".into()))
        })
        .unwrap()
    };
    let (mut j, mut catalog, _) = open();
    assert!(matches!(catalog.lightroom_identity(), LightroomIdentity::Ready(_)));
    let add = photo(&mut catalog);
    let first = match &add {
        Op::AddPhoto { photo } => photo.id,
        _ => panic!("photo fixture"),
    };
    let mut stage = LightroomStage::new(catalog.lightroom_identity(), 0).unwrap();
    stage.set_photo("source-a-image-1".into(), first.0).unwrap();
    let delta = stage.finish(false).unwrap().delta.unwrap();
    let op = Op::Batch { ops: vec![add, Op::LightroomIdentityDelta { delta, reverse: false }] };
    catalog.apply_new(op.clone()).unwrap();
    j.append(&[op]).unwrap();
    let historical = catalog.clone();
    j.snapshot(&catalog).unwrap();
    drop(j);

    let (mut j, mut catalog, _) = open();
    assert_eq!(catalog.lightroom_identity(), historical.lightroom_identity());
    let add = photo(&mut catalog);
    let second = match &add {
        Op::AddPhoto { photo } => photo.id,
        _ => panic!("photo fixture"),
    };
    let mut stage = LightroomStage::new(catalog.lightroom_identity(), 0).unwrap();
    stage.set_photo("source-b-image-1".into(), second.0).unwrap();
    let delta = stage.finish(false).unwrap().delta.unwrap();
    let op = Op::Batch { ops: vec![add, Op::LightroomIdentityDelta { delta, reverse: false }] };
    catalog.apply_new(op.clone()).unwrap();
    j.append(&[op]).unwrap();
    let current = catalog.clone();
    drop(j);

    let (mut j, catalog, _) = open();
    assert_eq!(catalog.lightroom_identity(), current.lightroom_identity());
    let restored = j.restore_catalog(&catalog, historical.clone()).unwrap();
    assert_eq!(restored.lightroom_identity(), historical.lightroom_identity());
    assert_eq!(restored.len(), 1);
    drop(j);
    let (_, catalog, _) = open();
    assert_eq!(catalog.lightroom_identity(), historical.lightroom_identity());
    let stage = LightroomStage::new(catalog.lightroom_identity(), 0).unwrap();
    assert_eq!(stage.photo("source-a-image-1"), Some(first.0));
    assert_eq!(stage.photo("source-b-image-1"), None);
}

#[test]
fn lightroom_identity_partial_rollback_replay_retires_and_old_inverse_cannot_revive() {
    use crate::lightroom_identity::{LightroomIdentity, LightroomStage};
    let files = MemStore::new();
    let (mut j, mut catalog, _) = Journal::open(Box::new(files.clone())).unwrap();
    let mut ops = Vec::new();
    for _ in 0..2 {
        let add = photo(&mut catalog);
        catalog.apply(add.clone()).unwrap();
        ops.push(add);
    }
    let ids: Vec<_> = catalog.photos().map(|p| p.id).collect();
    let stack = catalog.alloc_stack_id();
    let add_stack = Op::AddStack { stack: Stack { id: stack, photos: ids.clone(), collapsed: false } };
    catalog.apply(add_stack.clone()).unwrap();
    ops.push(add_stack);
    let mut stage = LightroomStage::new(catalog.lightroom_identity(), 0).unwrap();
    stage.set_photo("source-a-image-1".into(), ids[0].0).unwrap();
    let delta = stage.finish(false).unwrap().delta.unwrap();
    let authority = Op::LightroomIdentityDelta { delta, reverse: false };
    let inverse = catalog.apply(authority.clone()).unwrap();
    ops.push(authority);
    j.append(&ops).unwrap();
    j.snapshot(&catalog).unwrap();

    // Actual partial rollback mechanism of the existing Cull regression.
    let partial =
        Op::Batch { ops: vec![Op::RemovePhoto { id: ids[0] }, Op::RemoveStack { id: stack }, Op::SetRating { id: PhotoId(9999), rating: 1 }] };
    assert!(matches!(catalog.apply(partial.clone()), Err(CatalogError::PartlyApplied { .. })));
    assert!(matches!(catalog.lightroom_identity(), LightroomIdentity::Unavailable));
    j.append(&[partial]).unwrap();
    drop(j);
    let (mut j, mut reopened, report) = Journal::open(Box::new(files.clone())).unwrap();
    assert_eq!(report.failed, 0, "PartlyApplied replay is counted as done");
    assert!(matches!(reopened.lightroom_identity(), LightroomIdentity::Unavailable));
    reopened.apply(inverse.clone()).unwrap();
    j.append(&[inverse]).unwrap();
    assert!(matches!(reopened.lightroom_identity(), LightroomIdentity::Unavailable));
    drop(j);
    let (_, reopened, _) = Journal::open(Box::new(files)).unwrap();
    assert!(matches!(reopened.lightroom_identity(), LightroomIdentity::Unavailable));
}

#[test]
fn positive_lightroom_bindings_survive_contiguous_retry_and_incomplete_tail_without_extra_compaction() {
    use crate::lightroom_identity::LightroomStage;
    let files = MemStore::new();
    let (mut j, mut catalog, _) = Journal::open(Box::new(files.clone())).unwrap();
    let add = photo(&mut catalog);
    let id = match &add {
        Op::AddPhoto { photo } => photo.id,
        _ => panic!("photo fixture"),
    };
    let mut stage = LightroomStage::new(catalog.lightroom_identity(), 0).unwrap();
    stage.set_photo("authored-scoped-image".into(), id.0).unwrap();
    let delta = stage.finish(false).unwrap().delta.unwrap();
    let op = Op::Batch { ops: vec![add, Op::LightroomIdentityDelta { delta, reverse: false }] };
    catalog.apply_new(op.clone()).unwrap();
    j.append(&[op]).unwrap();
    j.snapshot(&catalog).unwrap();
    let identity = catalog.lightroom_identity().clone();
    assert!(identity.has_positive_bindings());
    let mark = Op::SetFlag { id, flag: Flag::Pick };
    let seq = j.seq() + 1;
    drop(j);
    // An actual valid contiguous retry is glued to an incomplete prefix.
    let mut retried = b"partial append".to_vec();
    retried.extend_from_slice(format!("{}\n", encode_record(seq, &mark)).as_bytes());
    files.set(LOG, retried.clone());
    let (j, loaded, report) = Journal::open(Box::new(files.clone())).unwrap();
    assert_eq!(j.seq(), seq);
    assert_eq!(report.torn_fragments, 1);
    assert_eq!(report.torn_bytes, 0);
    assert_eq!(loaded.lightroom_identity(), &identity);
    assert_eq!(loaded.photo(id).unwrap().flag, Flag::Pick);
    assert_eq!(files.get(LOG).unwrap().len(), retried.len(), "valid retry log retained");
    drop(j);
    // A final incomplete record cannot authorize replay: retain the valid
    // preceding prefix's identity, without the extra recovery snapshot.
    let valid_len = retried.len();
    retried.extend_from_slice(b"{\"seq\":");
    files.set(LOG, retried);
    let (j, loaded, report) = Journal::open(Box::new(files.clone())).unwrap();
    assert_eq!(j.seq(), seq);
    assert_eq!(report.torn_bytes, 7);
    assert!(report.damaged.is_none());
    assert_eq!(loaded.lightroom_identity(), &identity);
    assert_eq!(loaded.photo(id).unwrap().flag, Flag::Pick);
    assert_eq!(files.get(LOG).unwrap().len(), valid_len, "only the incomplete tail dropped");
}

#[test]
fn lightroom_uncertain_positive_gap_has_durable_fence_before_recovery_snapshot_failure() {
    use crate::lightroom_identity::{LightroomIdentity, LightroomStage};
    const FENCE: &str = "catalog.lightroom-identity-recovery-v1008";
    let files = MemStore::new();
    let (mut j, mut catalog, _) = Journal::open(Box::new(files.clone())).unwrap();
    let add = photo(&mut catalog);
    let id = match &add {
        Op::AddPhoto { photo } => photo.id,
        _ => panic!("photo fixture"),
    };
    let mut stage = LightroomStage::new(catalog.lightroom_identity(), 0).unwrap();
    stage.set_photo("authored-image".into(), id.0).unwrap();
    let album_id = catalog.alloc_album_id();
    stage.set_collection("authored-collection".into(), album_id.0).unwrap();
    let delta = stage.finish(false).unwrap().delta.unwrap();
    let mut album = Album::new(album_id, "Retain album");
    album.photos = vec![id];
    let batch = Op::Batch {
        ops: vec![add, Op::AddAlbum { album }, Op::SetFlag { id, flag: Flag::Pick }, Op::LightroomIdentityDelta { delta, reverse: false }],
    };
    catalog.apply_new(batch.clone()).unwrap();
    j.append(&[batch]).unwrap();
    j.snapshot(&catalog).unwrap();
    assert!(catalog.lightroom_identity().has_positive_bindings());
    let ordinary_before = catalog.photo(id).unwrap().flag;
    // A complete future record after a sequence gap is genuine uncertainty,
    // not an incomplete final append. Fail the subsequent required snapshot.
    let future = Op::SetFlag { id, flag: Flag::Reject };
    files.set(LOG, format!("{}\n", encode_record(j.seq() + 2, &future)).into_bytes());
    drop(j);
    let refusing = Refusing { files: files.clone(), refuse: |name| name.starts_with("catalog.log.damaged-") };
    let err = Journal::open(Box::new(refusing)).err().expect("cannot keep the damaged log");
    assert!(err.to_string().contains("disk full"));
    assert!(files.get(FENCE).is_none(), "no new fence before the damaged copy can be kept");
    let refusing = Refusing { files: files.clone(), refuse: |name| name == SNAPSHOT };
    assert!(Journal::open(Box::new(refusing)).is_err());
    assert!(files.get(FENCE).is_some(), "durable recovery fence must precede replacement");
    let (_, recovered, _) = Journal::open(Box::new(files.clone())).unwrap();
    assert!(matches!(recovered.lightroom_identity(), LightroomIdentity::Unavailable));
    assert_eq!(recovered.photo(id).unwrap().flag, ordinary_before);
    assert_eq!(recovered.album(album_id).unwrap().photos, vec![id]);
    assert!(files.get(FENCE).is_none(), "remove marker only after durable recovered snapshot");
}

#[test]
fn log_only_older_owner_keeps_ordinary_edit_access_if_upgrade_is_deferred() {
    use crate::lightroom_identity::LightroomIdentity;
    let mut catalog = Catalog::new();
    let add = photo(&mut catalog);
    let id = match &add {
        Op::AddPhoto { photo } => photo.id,
        _ => panic!("photo fixture"),
    };
    let m = MemStore::new();
    m.set(LOG, format!("{}\n", encode_record(1, &add)).into_bytes());
    let refusing = Refusing { files: m.clone(), refuse: |name| name == SNAPSHOT };
    let (mut j, mut loaded, report) = Journal::open(Box::new(refusing)).unwrap();
    assert_eq!(report.upgraded_from, None);
    assert!(matches!(loaded.lightroom_identity(), LightroomIdentity::Unavailable));
    assert!(m.get(SNAPSHOT).is_none());
    let edit = Op::SetRating { id, rating: 4 };
    loaded.apply(edit.clone()).unwrap();
    j.append(&[edit]).unwrap();
    drop(j);
    let (_, reopened, report) = Journal::open(Box::new(m)).unwrap();
    assert_eq!(report.upgraded_from, Some(0));
    assert_eq!(reopened.photo(id).unwrap().rating, 4);
    assert!(matches!(reopened.lightroom_identity(), LightroomIdentity::Unavailable));
}

#[test]
fn empty_lightroom_authority_survives_rejected_atomic_import_frame_without_partial_domain_state() {
    use crate::lightroom_identity::LightroomStage;

    fn import(catalog: &mut Catalog, master: PhotoId) -> (Op, PhotoId, AlbumId) {
        let mut copy = (**catalog.photo(master).unwrap()).clone();
        let copy_id = catalog.alloc_photo_id();
        copy.id = copy_id;
        copy.copy_of = Some(master);
        copy.copy_name = Some("Authored copy".into());
        let album_id = catalog.alloc_album_id();
        let mut album = Album::new(album_id, "Authored collection");
        album.photos = vec![copy_id];
        let mut stage = LightroomStage::new(catalog.lightroom_identity(), 0).unwrap();
        assert_eq!(stage.photo("authored-copy"), None);
        assert_eq!(stage.collection("authored-collection"), None);
        stage.set_photo("authored-copy".into(), copy_id.0).unwrap();
        stage.set_collection("authored-collection".into(), album_id.0).unwrap();
        let delta = stage.finish(false).unwrap().delta.unwrap();
        let batch = Op::Batch {
            ops: vec![Op::AddPhoto { photo: Box::new(copy) }, Op::AddAlbum { album }, Op::LightroomIdentityDelta { delta, reverse: false }],
        };
        (batch, copy_id, album_id)
    }

    // Check both a final bad frame (ordinary torn-tail recovery) and a bad middle
    // frame followed by a CRC-valid ordinary record (ordinary damaged-log recovery).
    for middle in [false, true] {
        let files = MemStore::new();
        let (mut j, mut catalog, _) = Journal::open(Box::new(files.clone())).unwrap();
        let add = photo(&mut catalog);
        let master = match &add {
            Op::AddPhoto { photo } => photo.id,
            _ => panic!("photo fixture"),
        };
        catalog.apply_new(add.clone()).unwrap();
        j.append(&[add]).unwrap();
        j.snapshot(&catalog).unwrap();
        let empty = catalog.lightroom_identity().clone();
        assert!(!empty.has_positive_bindings());
        let pick = Op::SetFlag { id: master, flag: Flag::Pick };
        catalog.apply_new(pick.clone()).unwrap();
        j.append(&[pick]).unwrap();

        let (batch, rejected_copy, rejected_album) = import(&mut catalog, master);
        // Prove the rejected body is a valid, complete domain+identity batch.
        catalog.apply_new(batch.clone()).unwrap();
        assert_eq!(catalog.len(), 2);
        assert_eq!(catalog.album(rejected_album).unwrap().photos, vec![rejected_copy]);
        assert!(catalog.lightroom_identity().has_positive_bindings());
        let seq = j.seq() + 1;
        let mut bad = encode_record(seq, &batch);
        assert_eq!(journal::decode_record(&bad), Some((seq, batch)));
        // Change only the stored CRC, with no independently computed checksum.
        let start = bad.find("\"crc\":").unwrap() + "\"crc\":".len();
        let end = start + bad[start..].find(',').unwrap();
        let crc: u32 = bad[start..end].parse().unwrap();
        bad.replace_range(start..end, &(crc ^ 1).to_string());
        assert!(journal::decode_record(&bad).is_none());
        let mut log = files.get(LOG).unwrap();
        log.extend_from_slice(format!("{bad}\n").as_bytes());
        if middle {
            let after = Op::SetFlag { id: master, flag: Flag::Reject };
            log.extend_from_slice(format!("{}\n", encode_record(seq + 1, &after)).as_bytes());
        }
        files.set(LOG, log);
        drop(j);

        let (mut j, mut recovered, report) = Journal::open(Box::new(files.clone())).unwrap();
        assert_eq!(j.seq(), seq - 1);
        assert_eq!(report.failed, 0);
        assert_eq!(report.damaged.is_some(), middle);
        assert_eq!(report.torn_bytes > 0, !middle);
        assert_eq!(recovered.photo(master).unwrap().flag, Flag::Pick);
        assert_eq!(recovered.len(), 1);
        assert!(recovered.photo(rejected_copy).is_none());
        assert_eq!(recovered.albums().count(), 0);
        assert!(recovered.album(rejected_album).is_none());
        assert_eq!(recovered.lightroom_identity(), &empty);

        // The accepted prefix had no Lightroom bindings, and no part of the
        // rejected frame applied. A fresh canonical transaction may now commit.
        let (fresh, copy_id, album_id) = import(&mut recovered, master);
        recovered.apply_new(fresh.clone()).unwrap();
        j.append(&[fresh]).unwrap();
        drop(j);
        let (_, reopened, _) = Journal::open(Box::new(files)).unwrap();
        assert_eq!(reopened.len(), 2);
        assert_eq!(reopened.albums().count(), 1);
        assert_eq!(reopened.photo(copy_id).unwrap().copy_of, Some(master));
        assert_eq!(reopened.album(album_id).unwrap().photos, vec![copy_id]);
        assert_eq!(reopened.photo(master).unwrap().flag, Flag::Pick);
        let stage = LightroomStage::new(reopened.lightroom_identity(), 0).unwrap();
        assert_eq!(stage.photo("authored-copy"), Some(copy_id.0));
        assert_eq!(stage.collection("authored-collection"), Some(album_id.0));
    }
}

#[test]
fn lightroom_delta_and_later_xmp_system_intent_can_share_numbered_journal_batch() {
    use crate::lightroom_identity::LightroomStage;
    let files = MemStore::new();
    let (mut j, mut catalog, _) = Journal::open(Box::new(files.clone())).unwrap();
    let add = photo(&mut catalog);
    let id = match &add {
        Op::AddPhoto { photo } => photo.id,
        _ => panic!("photo fixture"),
    };
    let mut stage = LightroomStage::new(catalog.lightroom_identity(), 0).unwrap();
    stage.set_photo("authored-image".into(), id.0).unwrap();
    let delta = stage.finish(false).unwrap().delta.unwrap();
    let intent = XmpIntent { version: 1, pending: true };
    let record = Op::Batch {
        ops: vec![add, Op::LightroomIdentityDelta { delta, reverse: false }, Op::SetXmpIntent { id, expected: None, value: Some(intent) }],
    };
    // Importer terminal delta may have system XMP receipt bookkeeping appended
    // before journal persistence; require the actual general batch semantics.
    catalog.apply(record.clone()).unwrap();
    j.append(&[record]).unwrap();
    let witness = catalog.to_snapshot();
    drop(j);
    let (_, reopened, _) = Journal::open(Box::new(files)).unwrap();
    assert_eq!(reopened.to_snapshot(), witness);
    assert!(reopened.lightroom_identity().has_positive_bindings());
}
