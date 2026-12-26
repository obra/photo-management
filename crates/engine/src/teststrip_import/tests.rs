use super::*;
use crate::lightroom_fixture::{self as fixture, Field, Table, text};
use crate::tests::TestDir;

const ASSETS: &str = "id TEXT PRIMARY KEY, original_path TEXT, metadata_json TEXT, technical_metadata_json TEXT, content_hash TEXT, bonded_to_asset_id TEXT, created_at REAL";
fn row(id: &str, path: &Path, metadata: Value, rotation: i32, quick: Option<&str>, bond: Option<&str>) -> Vec<Field> {
    vec![
        text(id),
        text(path.to_str().unwrap()),
        text(&metadata.to_string()),
        text(&json!({"rotation":rotation}).to_string()),
        quick.map_or(Field::Null, text),
        bond.map_or(Field::Null, text),
        Field::Real(1_700_000_000.0),
    ]
}
fn jpeg(path: &Path) {
    let rgb = vec![110; 48 * 32 * 3];
    let img = lightcraft_codecs::EncodeImage { width: 48, height: 32, channels: 3, samples: lightcraft_codecs::Samples::U8(&rgb) };
    let bytes = lightcraft_codecs::encode_jpeg(&img, 90, lightcraft_codecs::ChromaSubsampling::default(), &Default::default()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn preview_and_apply_preserve_current_decisions_skip_ai_and_undo_everything() {
    let dir = TestDir::new("oldlib-import");
    let source = dir.join("catalog.sqlite");
    let existing = dir.join("existing.jpg");
    let new = dir.join("new.jpg");
    jpeg(&existing);
    jpeg(&new);
    let mut s = Session::new().with_fs();
    s.xmp.auto_write = true;
    let existing_sidecar = dir.join("existing.xmp");
    let sentinel = b"synthetic sidecar the migration must leave alone";
    std::fs::write(&existing_sidecar, sentinel).unwrap();
    let id = s.catalog.alloc_photo_id();
    let mut p = Photo::new(id, Source::File { path: existing.to_str().unwrap().into() }, "existing.jpg", "JPEG", 48, 32, "then");
    p.rating = 4;
    p.flag = Flag::Pick;
    s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    fixture::write(
        &source,
        &[
            Table {
                name: "assets",
                columns: ASSETS,
                rows: vec![
                    row(
                        "a",
                        &existing,
                        json!({"flag":"reject","rating":2,"keywords":["kept","ghost"],"aiUnconfirmedKeywords":["ghost"],"caption":"ghost","aiUnconfirmedFields":["caption"]}),
                        0,
                        None,
                        None,
                    ),
                    row("b", &new, json!({"flag":"reject","rating":3,"colorLabel":"blue","caption":"confirmed"}), 90, None, None),
                    row("c", &dir.join("missing.jpg"), json!({"rating":5}), 0, None, None),
                ],
            },
            Table {
                name: "people",
                columns: "id TEXT PRIMARY KEY, name TEXT",
                rows: vec![vec![text("person-a"), text("Ada")], vec![text("person-ai"), text("Ghost")]],
            },
            Table {
                name: "person_assets",
                columns: "person_id TEXT, asset_id TEXT, origin TEXT",
                rows: vec![
                    vec![text("person-a"), text("a"), text("user")],
                    vec![text("person-a"), text("b"), text("user")],
                    vec![text("person-ai"), text("a"), text("ai")],
                ],
            },
            Table {
                name: "person_faces",
                columns: "person_id TEXT, asset_id TEXT, origin TEXT",
                rows: vec![vec![text("person-ai"), text("b"), text("ai")]],
            },
            Table {
                name: "work_sessions",
                columns: "id TEXT PRIMARY KEY, kind TEXT, title TEXT, output_set_ids_json TEXT",
                rows: vec![vec![text("batch-a"), text("ingest"), text("Batch one"), text(r#"[{"rawValue":"set-a"}]"#)]],
            },
            Table {
                name: "asset_sets",
                columns: "id TEXT PRIMARY KEY, name TEXT, membership_json TEXT",
                rows: vec![vec![text("set-a"), text("Selected"), text(r#"{"manual":{"_0":[{"rawValue":"a"},{"rawValue":"b"}]}}"#)]],
            },
        ],
    );
    let source_bytes = std::fs::read(&source).unwrap();
    let existing_bytes = std::fs::read(&existing).unwrap();
    let new_bytes = std::fs::read(&new).unwrap();
    let revision = s.catalog.revision;
    let next = (s.catalog.next_photo_id(), s.catalog.next_album_id());
    let undo_len = s.undo.len();
    let preview = s.execute(COMMAND, &json!({"path":source})).unwrap();
    assert_eq!(
        (preview["preview"].as_bool(), preview["added"].as_u64(), preview["changed"].as_u64(), preview["missing"].as_u64()),
        (Some(true), Some(1), Some(1), Some(1))
    );
    assert_eq!(s.catalog.len(), 1);
    assert_eq!(s.catalog.revision, revision);
    assert_eq!((s.catalog.next_photo_id(), s.catalog.next_album_id()), next);
    assert_eq!(s.undo.len(), undo_len);
    assert_eq!(s.catalog.albums().count(), 0);
    assert!(s.catalog.photo(id).unwrap().meta.confirmed_people.is_empty());
    assert!(s.execute(COMMAND, &json!({"path":source,"preview":false,"udpateExisting":true})).is_err());
    assert_eq!(s.catalog.revision, revision);
    let applied = s.execute(COMMAND, &json!({"path":source,"preview":false})).unwrap();
    assert_eq!(applied["added"], 1);
    let mut expected = preview.clone();
    expected["preview"] = json!(false);
    assert_eq!(applied, expected, "unchanged input must produce the same precise plan");
    assert_imported_and_undo(&mut s, id, &applied, undo_len);
    assert_eq!(std::fs::read(existing_sidecar).unwrap(), sentinel);
    assert_eq!(std::fs::read(source).unwrap(), source_bytes);
    assert_eq!(std::fs::read(existing).unwrap(), existing_bytes);
    assert_eq!(std::fs::read(new).unwrap(), new_bytes);
    assert!(!dir.join("new.xmp").exists() && !dir.join("new.jpg.xmp").exists());
}

fn assert_imported_and_undo(s: &mut Session, id: PhotoId, applied: &Value, undo_len: usize) {
    assert_eq!(s.undo.len(), undo_len + 1);
    assert_eq!(s.catalog.len(), 2);
    let first = s.catalog.photo(id).unwrap();
    assert_eq!((first.rating, first.flag), (4, Flag::Pick));
    assert_eq!(first.meta.keywords, vec!["kept"]);
    assert!(first.meta.caption.is_empty());
    let imported = s.catalog.photos().find(|p| p.id != id).unwrap();
    assert_eq!(
        (imported.rating, imported.flag, imported.label, imported.develop.orientation),
        (3, Flag::Reject, Some(ColorLabel::Blue), Orientation::Rotate90)
    );
    let people = s.catalog.people();
    assert_eq!(people.len(), 1);
    assert_eq!((people[0].name.as_str(), people[0].count, people[0].face), ("Ada", 2, None));
    assert_eq!(s.catalog.albums().count(), 2);
    assert_eq!(applied["importBatches"], 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.catalog.len(), 1);
    assert_eq!(s.catalog.albums().count(), 0);
    let original = s.catalog.photo(id).unwrap();
    assert_eq!((original.rating, original.flag), (4, Flag::Pick));
    assert!(original.meta.confirmed_people.is_empty() && original.meta.keywords.is_empty());
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.catalog.len(), 2);
}

#[test]
fn moved_photo_matches_unique_old_quick_hash_and_name() {
    let dir = TestDir::new("oldlib-moved");
    let current = dir.join("a.jpg");
    jpeg(&current);
    let probe = Files::default().probe(&current, &Reading::default()).unwrap();
    let mut s = Session::new();
    let id = s.catalog.alloc_photo_id();
    let mut photo = Photo::new(id, Source::File { path: current.to_str().unwrap().into() }, "a.jpg", "JPEG", 48, 32, "then");
    photo.quick_hash = Some(probe.quick_hash.clone());
    s.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
    let catalog = dir.join("catalog.sqlite");
    fixture::write(
        &catalog,
        &[Table {
            name: "assets",
            columns: ASSETS,
            rows: vec![row("a", &dir.join("old/a.jpg"), json!({"rating":5}), 0, Some(&probe.quick_hash), None)],
        }],
    );
    let result = s.execute(COMMAND, &json!({"path":catalog,"preview":false})).unwrap();
    assert_eq!(result["quickMatched"], 1);
    assert_eq!(s.catalog.len(), 1);
    assert_eq!(s.catalog.photo(id).unwrap().rating, 5);
}

#[test]
fn malformed_database_and_invalid_boolean_never_apply() {
    let dir = TestDir::new("oldlib-corrupt");
    let catalog = dir.join("catalog.sqlite");
    std::fs::write(&catalog, b"not a database").unwrap();
    let mut s = Session::new();
    assert!(s.execute(COMMAND, &json!({"path":catalog,"preview":false})).is_err());
    assert!(s.execute(COMMAND, &json!({"path":catalog,"preview":"false"})).is_err());
    assert!(s.catalog.is_empty());
}

#[test]
fn committed_legacy_wal_is_read_and_trailing_uncommitted_frame_is_not() {
    // Fixture pages and WAL checksum use SQLite file format §4.2.
    fn sum(bytes: &[u8], mut state: (u32, u32)) -> (u32, u32) {
        for pair in bytes.as_chunks::<8>().0 {
            state.0 = state.0.wrapping_add(u32::from_le_bytes(pair[..4].try_into().unwrap())).wrapping_add(state.1);
            state.1 = state.1.wrapping_add(u32::from_le_bytes(pair[4..].try_into().unwrap())).wrapping_add(state.0);
        }
        state
    }
    let dir = TestDir::new("oldlib-wal");
    let catalog = dir.join("old.sqlite");
    let changed = dir.join("changed.sqlite");
    let latest = dir.join("latest.sqlite");
    let photo = dir.join("photo.jpg");
    for (path, rating) in [(&catalog, 1), (&changed, 4), (&latest, 5)] {
        fixture::write(path, &[Table { name: "assets", columns: ASSETS, rows: vec![row("a", &photo, json!({"rating":rating}), 0, None, None)] }]);
    }
    let original = std::fs::read(&catalog).unwrap();
    let page = u16::from_be_bytes(original[16..18].try_into().unwrap()) as usize;
    let mut wal = vec![0; 32];
    wal[..4].copy_from_slice(&0x377f0682u32.to_be_bytes());
    wal[4..8].copy_from_slice(&3_007_000u32.to_be_bytes());
    wal[8..12].copy_from_slice(&(page as u32).to_be_bytes());
    wal[16..20].copy_from_slice(&17u32.to_be_bytes());
    let mut state = sum(&wal[..24], (0, 0));
    wal[24..28].copy_from_slice(&state.0.to_be_bytes());
    wal[28..32].copy_from_slice(&state.1.to_be_bytes());
    for (path, commit) in [(&changed, 2u32), (&latest, 0)] {
        let db = std::fs::read(path).unwrap();
        let mut frame = vec![0; 24 + page];
        frame[..4].copy_from_slice(&2u32.to_be_bytes());
        frame[4..8].copy_from_slice(&commit.to_be_bytes());
        frame[8..12].copy_from_slice(&17u32.to_be_bytes());
        frame[24..].copy_from_slice(&db[page..2 * page]);
        state = sum(&frame[..8], state);
        state = sum(&frame[24..], state);
        frame[16..20].copy_from_slice(&state.0.to_be_bytes());
        frame[20..24].copy_from_slice(&state.1.to_be_bytes());
        wal.extend(frame);
    }
    let wal_path = dir.join("old.sqlite-wal");
    std::fs::write(&wal_path, wal).unwrap();
    let recovered = reader::read(&catalog).unwrap();
    assert_eq!(recovered.assets[0].metadata.rating, Some(4));
    assert_eq!(std::fs::metadata(&catalog).unwrap().len(), original.len() as u64);
}

#[test]
fn legacy_xmp_properties_read_write_and_unknown_aliases_survive() {
    let old = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:legacy="https://teststrip.app/xmp/1.0/" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:other="urn:other" legacy:Pick="pick" legacy:Rotation="90" xmp:Rating="3" other:Unknown="keep"/></rdf:RDF></x:xmpmeta>"#;
    let data = crate::sidecar::parse_sidecar(old, crate::crs::Target::Rendered).unwrap();
    assert_eq!((data.flag, data.rating), (Some(Flag::Pick), Some(3)));
    assert!(matches!(data.develop,Some(crate::sidecar::DevelopPatch::Partial(v)) if v["orientation"]=="Rotate90"));
    let mut p = Photo::new(PhotoId(1), Source::File { path: "/photo.jpg".into() }, "photo.jpg", "JPEG", 48, 32, "then");
    p.flag = Flag::Reject;
    p.rating = 4;
    Arc::make_mut(&mut p.develop).orientation = Orientation::Rotate180;
    let fresh = crate::sidecar::sidecar_packet_with(&p, &Default::default(), false, None, crate::export::MetadataPolicy::All);
    let packet =
        lightcraft_meta::merge_xmp(old, &fresh, lightcraft_meta::MergeRules { owned: crate::sidecar::OWNED, owned_if_present: &[] }).unwrap();
    let parsed = lightcraft_meta::parse_xmp(&packet).unwrap();
    assert_eq!(parsed.properties.get("ts:Pick").unwrap(), &["reject"]);
    assert_eq!(parsed.properties.get("ts:Rotation").unwrap(), &["180"]);
    assert_eq!(parsed.properties.get("other:Unknown").unwrap(), &["keep"]);
    let data = crate::sidecar::parse_sidecar(&packet, crate::crs::Target::Rendered).unwrap();
    assert_eq!((data.flag, data.rating), (Some(Flag::Reject), Some(4)));
}

/// Optional native perf gate: sqlite3 is used only to create 130,000 synthetic
/// rows across real b-tree pages, not as an importer dependency. Every record
/// matches an existing catalog photo, so no original file reads are necessary.
#[test]
#[ignore = "explicit 130k synthetic benchmark; requires sqlite3 CLI"]
fn preview_130000_already_cataloged_photos() {
    const N: u64 = 130_000;
    let dir = TestDir::new("oldlib-large");
    let db = dir.join("old.sqlite");
    let sql = format!(
        "CREATE TABLE assets({ASSETS}); WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<{N}) INSERT INTO assets SELECT printf('id-%d',i), printf('/synthetic-teststrip/photo-%d.jpg',i), '{{\"rating\":3,\"flag\":\"pick\",\"keywords\":[\"sample\"]}}', '{{\"rotation\":0}}', NULL, NULL,1700000000 FROM seq;"
    );
    assert!(std::process::Command::new("sqlite3").arg(&db).arg(sql).status().unwrap().success());
    let mut s = Session::new();
    let ops = (1..=N)
        .map(|i| {
            let name = format!("photo-{i}.jpg");
            let path = format!("/synthetic-teststrip/{name}");
            let mut p = Photo::new(PhotoId(i), Source::File { path }, &name, "JPEG", 48, 32, "then");
            p.rating = 4;
            Op::AddPhoto { photo: Box::new(p) }
        })
        .collect();
    s.catalog.apply(Op::Batch { ops }).unwrap();
    let t = std::time::Instant::now();
    let report = s.execute(COMMAND, &json!({"path":db,"detailsLimit":1})).unwrap();
    let elapsed = t.elapsed();
    eprintln!(
        "130000 matched preview: {elapsed:?}, {} detail records, {} returned",
        report["detailsCount"],
        report["details"].as_array().unwrap().len()
    );
    assert_eq!(report["matched"], N);
    assert_eq!(report["changed"], N);
    assert_eq!(s.catalog.len(), N as usize);
    assert!(elapsed.as_secs_f64() < 60.0, "preview took {elapsed:?}");
}

#[test]
fn older_minimal_schema_and_ambiguous_duplicates() {
    let dir = TestDir::new("oldlib-minimal");
    let db = dir.join("old.sqlite");
    let composed = dir.join("Café.jpg");
    let mut s = Session::new();
    let id = s.catalog.alloc_photo_id();
    let mut p = Photo::new(id, Source::File { path: composed.to_str().unwrap().into() }, "Café.jpg", "JPEG", 48, 32, "then");
    p.rating = 5;
    p.flag = Flag::Pick;
    s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    fixture::write(
        &db,
        &[Table {
            name: "assets",
            columns: "id TEXT PRIMARY KEY, original_path TEXT, metadata_json TEXT",
            rows: vec![
                vec![text("one"), text(composed.to_str().unwrap()), text(r#"{"rating":2,"flag":"reject"}"#)],
                vec![text("two"), text(composed.to_str().unwrap()), text(r#"{"rating":1}"#)],
            ],
        }],
    );
    let preview = s.execute(COMMAND, &json!({"path":db})).unwrap();
    assert_eq!((preview["matched"].as_u64(), preview["failed"].as_u64()), (Some(1), Some(1)));
    let applied = s.execute(COMMAND, &json!({"path":db,"preview":false,"updateExisting":true})).unwrap();
    assert_eq!(applied["changed"], 1);
    assert_eq!((s.catalog.photo(id).unwrap().rating, s.catalog.photo(id).unwrap().flag), (2, Flag::Reject));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((s.catalog.photo(id).unwrap().rating, s.catalog.photo(id).unwrap().flag), (5, Flag::Pick));
}

#[test]
fn bonded_confirmed_decisions_and_conflicting_picks_remain_distinct() {
    let dir = TestDir::new("oldlib-bond");
    let db = dir.join("old.sqlite");
    let raw = dir.join("a.dng");
    let jpg = dir.join("a.jpg");
    let mut s = Session::new();
    for (i, path) in [(1, &raw), (2, &jpg)] {
        s.catalog
            .apply(Op::AddPhoto {
                photo: Box::new(Photo::new(
                    PhotoId(i),
                    Source::File { path: path.to_str().unwrap().into() },
                    path.file_name().unwrap().to_str().unwrap(),
                    "JPEG",
                    48,
                    32,
                    "then",
                )),
            })
            .unwrap();
    }
    fixture::write(
        &db,
        &[Table {
            name: "assets",
            columns: ASSETS,
            rows: vec![
                row("raw", &raw, json!({"flag":"pick","rating":4,"aiUnconfirmedFields":["rating"]}), 0, None, Some("jpg")),
                row("jpg", &jpg, json!({"flag":"reject","rating":3,"colorLabel":"blue"}), 0, None, None),
            ],
        }],
    );
    let report = s.execute(COMMAND, &json!({"path":db,"preview":false})).unwrap();
    assert_eq!(report["changed"], 2);
    assert_eq!((s.catalog.photo(PhotoId(1)).unwrap().rating, s.catalog.photo(PhotoId(1)).unwrap().flag), (3, Flag::Pick));
    assert_eq!((s.catalog.photo(PhotoId(2)).unwrap().rating, s.catalog.photo(PhotoId(2)).unwrap().flag), (3, Flag::Reject));
    assert!(report["warnings"].as_array().unwrap().iter().any(|w| w.as_str().is_some_and(|w| w.contains("conflicting flag"))));
}

#[test]
fn normalization_alias_only_matches_the_same_filesystem_entry() {
    let dir = TestDir::new("oldlib-alias");
    let db = dir.join("old.sqlite");
    let composed = dir.join("Café.jpg");
    let decomposed = dir.join("Cafe\u{301}.jpg");
    jpeg(&composed);
    let aliases = decomposed.exists();
    if !aliases {
        jpeg(&decomposed);
    }
    let mut s = Session::new();
    let id = s.catalog.alloc_photo_id();
    s.catalog
        .apply(Op::AddPhoto {
            photo: Box::new(Photo::new(id, Source::File { path: composed.to_str().unwrap().into() }, "Café.jpg", "JPEG", 48, 32, "then")),
        })
        .unwrap();
    fixture::write(&db, &[Table { name: "assets", columns: ASSETS, rows: vec![row("alias", &decomposed, json!({"rating":4}), 0, None, None)] }]);
    let report = s.execute(COMMAND, &json!({"path":db,"preview":false})).unwrap();
    assert_eq!(report["matched"], if aliases { 1 } else { 0 });
    assert_eq!(report["added"], if aliases { 0 } else { 1 });
    assert_eq!(s.catalog.photo(id).unwrap().rating, if aliases { 4 } else { 0 });
}

#[test]
fn missing_current_quick_identity_is_probed_or_refused_not_assumed() {
    let dir = TestDir::new("oldlib-current-quick");
    let db = dir.join("old.sqlite");
    let photo = dir.join("photo.jpg");
    jpeg(&photo);
    let actual = Files::default().probe(&photo, &Reading::default()).unwrap().quick_hash;
    let mut s = Session::new();
    let id = s.catalog.alloc_photo_id();
    s.catalog
        .apply(Op::AddPhoto {
            photo: Box::new(Photo::new(id, Source::File { path: photo.to_str().unwrap().into() }, "photo.jpg", "JPEG", 48, 32, "then")),
        })
        .unwrap();
    for (expected, matched) in [("0".repeat(64), false), (actual, true)] {
        fixture::write(
            &db,
            &[Table { name: "assets", columns: ASSETS, rows: vec![row("a", &photo, json!({"rating":4}), 0, Some(&expected), None)] }],
        );
        let result = s.execute(COMMAND, &json!({"path":db,"preview":false})).unwrap();
        assert_eq!(result["matched"], if matched { 1 } else { 0 });
        assert_eq!(result["failed"], if matched { 0 } else { 1 });
        assert_eq!(s.catalog.photo(id).unwrap().rating, if matched { 4 } else { 0 });
    }
}

#[test]
fn rerun_recovers_missing_photos_but_does_not_replace_user_album_membership() {
    let dir = TestDir::new("oldlib-rerun");
    let db = dir.join("old.sqlite");
    let first = dir.join("one.jpg");
    let missing = dir.join("two.jpg");
    jpeg(&first);
    fixture::write(
        &db,
        &[
            Table {
                name: "assets",
                columns: ASSETS,
                rows: vec![row("a", &first, json!({"rating":3}), 0, None, None), row("b", &missing, json!({"rating":5}), 0, None, None)],
            },
            Table {
                name: "asset_sets",
                columns: "id TEXT PRIMARY KEY, name TEXT, membership_json TEXT",
                rows: vec![vec![text("set-a"), text("Keepers"), text(r#"{"manual":{"_0":[{"rawValue":"a"},{"rawValue":"b"}]}}"#)]],
            },
        ],
    );
    let mut s = Session::new();
    let initial = s.execute(COMMAND, &json!({"path":db,"preview":false})).unwrap();
    assert_eq!((initial["added"].as_u64(), initial["missing"].as_u64()), (Some(1), Some(1)));
    let album = s.catalog.albums().next().unwrap().id;
    let photo = s.catalog.photos().next().unwrap().id;
    assert_eq!(s.catalog.album(album).unwrap().photos, vec![photo]);
    // A newer user edit must win even after the missing original appears.
    s.commit("User album edit", Op::SetAlbumPhotos { id: album, photos: vec![] }).unwrap();
    jpeg(&missing);
    let plan = s.execute(COMMAND, &json!({"path":db})).unwrap();
    assert_eq!(plan["added"], 1);
    assert_eq!(plan["missing"], 0);
    assert_eq!(plan["albums"], 0);
    assert!(plan["warnings"].as_array().unwrap().iter().any(|warning| warning.as_str().unwrap().contains("earlier imported album")));
    assert_eq!(s.catalog.len(), 1);
    let result = s.execute(COMMAND, &json!({"path":db,"preview":false})).unwrap();
    assert_eq!(result["added"], 1);
    assert_eq!(s.catalog.len(), 2);
    assert!(s.catalog.album(album).unwrap().photos.is_empty());
    assert_eq!(s.catalog.albums().count(), 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.catalog.len(), 1);
    assert!(s.catalog.album(album).unwrap().photos.is_empty());
}

#[test]
fn prepared_import_applies_only_to_the_same_catalog_revision() {
    let dir = TestDir::new("oldlib-prepared");
    let db = dir.join("old.sqlite");
    let photo = dir.join("a.jpg");
    jpeg(&photo);
    fixture::write(&db, &[Table { name: "assets", columns: ASSETS, rows: vec![row("a", &photo, json!({"rating":4}), 0, None, None)] }]);
    let mut s = Session::new();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let prepared = prepare_job(&s, db.clone(), false, 0, 200)(&cancel).unwrap();
    assert!(s.catalog.is_empty());
    assert_eq!(prepared.report()["added"], 1);
    let id = s.catalog.alloc_photo_id();
    s.commit(
        "different photo",
        Op::AddPhoto { photo: Box::new(Photo::new(id, Source::File { path: "/synthetic-other.jpg".into() }, "other", "JPEG", 1, 1, "then")) },
    )
    .unwrap();
    assert!(apply_prepared(&mut s, prepared).is_err());
    assert_eq!(s.catalog.len(), 1);
    let prepared = prepare_job(&s, db, false, 0, 200)(&cancel).unwrap();
    assert_eq!(apply_prepared(&mut s, prepared).unwrap()["added"], 1);
    assert_eq!(s.catalog.len(), 2);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.catalog.len(), 1);
}
