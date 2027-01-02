//! Photo ▸ Read Metadata from File says which photos it couldn't read, and why (#5535).

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use serde_json::json;

use crate::{LightcraftApp, Services};

#[test]
fn photos_whose_metadata_cannot_be_read_are_counted_with_the_first_reason() {
    let dir = std::env::temp_dir().join(format!("lc-ui-read-metadata-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = lightcraft_engine::Session::new().with_fs();
    for (id, name) in [(1, "one.jpg"), (2, "two.jpg"), (3, "good.jpg")] {
        let path = dir.join(name).to_string_lossy().to_string();
        let p = Photo::new(PhotoId(id), Source::File { path }, name, "JPEG", 640, 480, "2026-10-08");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
      <rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"/></rdf:RDF></x:xmpmeta>"#;
    std::fs::write(dir.join("good.xmp"), packet).unwrap();
    s.execute("library.select", &json!({"ids": [1]})).unwrap();
    let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });

    let read = app.run("photo.readMetadataFromFile", json!({"ids": [3]})).unwrap();
    assert_eq!(read["failed"], json!([]), "{read}");
    assert!(app.ui.toast.is_none() && app.ui.metadata_failed_toast.is_none(), "nothing failed: {:?}", app.ui.toast);

    let read = app.run("photo.readMetadataFromFile", json!({"ids": [1, 2, 3]})).unwrap();
    let reason = read["failed"][0]["error"].as_str().unwrap();
    // (the failure has its own toast line, under any notice the same read gave)
    let toast = crate::panels::shown_toast(&app.ui, app.tick_now()).map(|t| t.0).unwrap_or_default();
    assert!(toast.contains("2 photos") && toast.contains(reason), "{toast:?} / {read}");
    let _ = std::fs::remove_dir_all(&dir);
}

use lightcraft_catalog::{ColorLabel, Flag, MediaKind};
use serde_json::Value;
use std::path::PathBuf;

const RDF_OPEN: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:lc="http://ns.lightcraft.app/lc/1.0/" xmlns:ts="https://teststrip.app/xmp/1.0/">"#;
const RDF_CLOSE: &str = "</rdf:RDF></x:xmpmeta>";
const DM: &str = "http://ns.adobe.com/xap/1.0/DynamicMedia/";
const FIRST: &str = r#"<rdf:Description rdf:about="" xmlns:dm="http://ns.adobe.com/xap/1.0/DynamicMedia/" xmp:Rating="4" lc:flag="pick" ts:Pick="pick"><dm:pick>-1</dm:pick></rdf:Description>"#;
const LATE: &str =
    r#"<rdf:Description rdf:about="" xmlns:second="http://ns.adobe.com/xap/1.0/DynamicMedia/"><second:pick>1</second:pick></rdf:Description>"#;

fn rdf_packet(body: &str) -> String {
    format!("{RDF_OPEN}{body}{RDF_CLOSE}")
}

fn complete_conflict(rating: u8, flag: &str, standard: &str) -> String {
    rdf_packet(&format!(
        r#"<rdf:Description rdf:about="" xmlns:dm="{DM}" xmp:Rating="{rating}" lc:flag="{flag}" ts:Pick="{flag}"><dm:pick>{standard}</dm:pick></rdf:Description>"#
    ))
}

type Mark = (PhotoId, Flag, u8, Option<ColorLabel>, bool);

fn marks(app: &LightcraftApp) -> Vec<Mark> {
    let mut rows = app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label, p.deleted)).collect::<Vec<_>>();
    rows.sort_unstable_by_key(|r| r.0);
    rows
}

struct ReadFixture<'a> {
    name: &'a str,
    packet: Option<&'a str>,
    prior: (Flag, u8),
    applied: (Flag, u8),
    copy_of: Option<PhotoId>,
}

impl<'a> ReadFixture<'a> {
    fn new(name: &'a str, packet: Option<&'a str>, prior: (Flag, u8), applied: (Flag, u8)) -> Self {
        Self { name, packet, prior, applied, copy_of: None }
    }
}

fn sidecar_path(p: &std::path::Path) -> PathBuf {
    PathBuf::from(format!("{}.xmp", p.display()))
}

fn assert_fixture_pair(app: &LightcraftApp, fixtures: &[ReadFixture<'_>]) {
    if fixtures.first().is_some_and(|f| f.name == "frame.DNG") {
        assert_eq!(fixtures[1].name, "frame.JPG");
        assert_eq!(app.session.catalog.companion_of(PhotoId(2)), Some(PhotoId(1)));
        assert_eq!(app.session.catalog.companions(PhotoId(1)), &[PhotoId(2)]);
    }
}

/// Actual old command and actual authored external packet(s), not a stub.
/// The receipt under test is returned only after successful physical marking,
/// selection/failure/Undo witnesses. The no-observation follow-up exercises
/// the same live app so this cannot pass with a sticky previous result.
fn read_fixture(fixtures: &[ReadFixture<'_>], ids: &[u64], reads: &[u64], no_observation_followup: Option<u64>) -> (Value, Vec<PathBuf>) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = lightcraft_engine::Session::new().with_fs();
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut paths = Vec::new();
    let labels = [ColorLabel::Green, ColorLabel::Blue, ColorLabel::Red];
    for (i, f) in fixtures.iter().enumerate() {
        let id = PhotoId((i + 1) as u64);
        let label = Some(labels[i % labels.len()]);
        let path = dir.path().join(f.name);
        if let Some(packet) = f.packet {
            std::fs::write(sidecar_path(&path), packet).unwrap();
        }
        let raw = f.name.ends_with(".DNG");
        let mut p =
            Photo::new(id, Source::File { path: path.display().to_string() }, f.name, if raw { "DNG" } else { "JPEG" }, 640, 480, "2026-10-08");
        if raw {
            p.kind = MediaKind::Raw;
        }
        p.flag = f.prior.0;
        p.rating = f.prior.1;
        p.label = label;
        p.copy_of = f.copy_of;
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        before.push((id, f.prior.0, f.prior.1, label, false));
        after.push((id, f.applied.0, f.applied.1, label, false));
        paths.push(path);
    }
    s.execute("library.xmpPreferences", &json!({"autoWrite":false,"naming":"full"})).unwrap();
    let sentinel = fixtures.len() as u64;
    s.execute("library.select", &json!({"ids":[sentinel],"active":sentinel})).unwrap();
    let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
    let selection = app.session.selection.clone();
    let undo = app.session.undo.len();
    assert_eq!(marks(&app), before);
    assert_fixture_pair(&app, fixtures);
    let legacy_reads = reads.iter().map(|&id| json!({"id":id,"from":sidecar_path(&paths[id as usize - 1])})).collect::<Vec<_>>();
    let failures = ids.iter().copied().filter(|id| !reads.contains(id)).collect::<Vec<_>>();

    let read = app.run("photo.readMetadataFromFile", json!({"ids":ids})).unwrap();
    assert_eq!(read["read"], json!(legacy_reads), "legacy per-request-occurrence read receipt: {read}");
    let failed = read["failed"].as_array().unwrap();
    assert_eq!(failed.iter().map(|row| row["id"].as_u64().unwrap()).collect::<Vec<_>>(), failures, "{read}");
    for row in failed {
        assert!(!row["error"].as_str().unwrap().is_empty(), "{row}");
    }
    assert_eq!(marks(&app), after, "legacy applied physical flags, ratings, labels and deletion");
    assert_eq!(app.session.selection, selection);
    assert!(app.ui.dialog.is_none(), "generic explicit read is not a blocking native-menu result sheet");
    assert_eq!(app.session.undo.len(), undo + 1, "one original read transaction");
    if let Some(first) = failed.first() {
        let toast = crate::panels::shown_toast(&app.ui, app.tick_now()).map(|t| t.0).unwrap_or_default();
        assert!(toast.contains(first["error"].as_str().unwrap()), "mixed-result failure remains visible: {toast}");
    }
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(marks(&app), before, "one Undo restores all independent physical marks");
    assert_fixture_pair(&app, fixtures);
    assert_eq!(app.session.undo.len(), undo);
    assert_eq!(app.session.selection, selection);

    if let Some(id) = no_observation_followup {
        // A separate real explicit read, not a query of an old UI field.
        let next = app.run("photo.readMetadataFromFile", json!({"ids":[id]})).unwrap();
        assert_eq!(next["read"], json!([{"id":id,"from":sidecar_path(&paths[id as usize - 1])}]), "{next}");
        assert_eq!(next["failed"], json!([]), "{next}");
        let mut next_marks = before.clone();
        next_marks[id as usize - 1] = after[id as usize - 1];
        assert_eq!(marks(&app), next_marks);
        assert!(app.ui.dialog.is_none());
        assert_eq!(app.session.selection, selection);
        assert_eq!(app.session.undo.len(), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(marks(&app), before);
        assert_eq!(app.session.undo.len(), undo);
        assert_no_observations(&next, "a later ordinary read has no stale contradiction");
    }
    (read, paths)
}

fn assert_no_observations(read: &Value, case: &str) {
    assert!(read["decisionObservations"].is_null() || read["decisionObservations"] == json!([]), "{case}: {read}");
}

fn raw_jpeg_conflict(standard: &str, prior: Flag, standard_flag: &str) {
    let raw = complete_conflict(4, "pick", standard);
    let jpeg = complete_conflict(2, "reject", "-1");
    let (receipt, paths) = read_fixture(
        &[
            ReadFixture::new("frame.DNG", Some(&raw), (prior, 1), (Flag::Pick, 4)),
            ReadFixture::new("frame.JPG", Some(&jpeg), (Flag::Reject, 2), (Flag::Reject, 2)),
            ReadFixture::new("missing.JPG", None, (Flag::Pick, 3), (Flag::Pick, 3)),
        ],
        &[1, 2, 3],
        &[1, 2],
        None,
    );
    assert_eq!(
        receipt["decisionObservations"],
        json!([{"kind":"contradictoryFlags","id":1,"path":paths[0],"packetPath":sidecar_path(&paths[0]),
                "rating":4,"privateFlag":"pick","legacyFlag":"pick","standardFlag":standard_flag,
                "effectiveSource":"private","priorFlag":prior,"appliedFlag":"pick"}]),
        "expected actual per-original observation, not retainedFlag or changed authority: {receipt}"
    );
}

#[test]
fn explicit_read_reports_reject_conflict_without_new_authority() {
    raw_jpeg_conflict("-1", Flag::None, "reject");
}

#[test]
fn explicit_read_reports_neutral_conflict_without_new_authority() {
    raw_jpeg_conflict("0", Flag::Reject, "none");
}

fn ambiguous_and_duplicate(conflicting: bool) {
    let ambiguous = rdf_packet(&format!("{FIRST}{LATE}"));
    let projected = lightcraft_meta::parse_xmp(&ambiguous).unwrap();
    assert_eq!(projected.properties["xmpDM:pick"], vec!["-1".to_string(), "1".to_string()]);
    let second = if conflicting {
        complete_conflict(2, "reject", "0")
    } else {
        rdf_packet(&format!(r#"<rdf:Description rdf:about="" xmlns:dm="{DM}" xmp:Rating="2"><dm:pick>-1</dm:pick></rdf:Description>"#))
    };
    let (receipt, paths) = read_fixture(
        &[
            ReadFixture::new("ambiguous.JPG", Some(&ambiguous), (Flag::Reject, 1), (Flag::Pick, 4)),
            ReadFixture::new("duplicate.JPG", Some(&second), (Flag::Pick, 5), (Flag::Reject, 2)),
            ReadFixture::new("sentinel.JPG", None, (Flag::None, 3), (Flag::None, 3)),
        ],
        &[1, 2, 2],
        &[1, 2, 2],
        Some(1),
    );
    if conflicting {
        assert_eq!(
            receipt["decisionObservations"],
            json!([{"kind":"contradictoryFlags","id":2,"path":paths[1],"packetPath":sidecar_path(&paths[1]),
                    "rating":2,"privateFlag":"reject","legacyFlag":"reject","standardFlag":"none",
                    "effectiveSource":"private","priorFlag":"pick","appliedFlag":"reject"}]),
            "one physical id, despite two legacy successful reads; never choose an ambiguous alias value: {receipt}"
        );
    } else {
        assert_no_observations(&receipt, "ambiguous aliases and ordinary duplicate neither establish a contradiction");
    }
}

#[test]
fn explicit_read_deduplicates_physical_observations() {
    ambiguous_and_duplicate(true);
}

#[test]
fn explicit_read_ambiguity_and_ordinary_duplicate_are_not_observations() {
    ambiguous_and_duplicate(false);
}

fn one_packet_read(packet: &str, applied: (Flag, u8)) -> (Value, Vec<PathBuf>) {
    read_fixture(
        &[
            ReadFixture::new("frame.JPG", Some(packet), (Flag::Reject, 1), applied),
            ReadFixture::new("sentinel.JPG", None, (Flag::None, 3), (Flag::None, 3)),
        ],
        &[1],
        &[1],
        None,
    )
}

#[test]
fn explicit_read_complete_scalar_is_observable() {
    let (receipt, paths) = one_packet_read(&rdf_packet(FIRST), (Flag::Pick, 4));
    assert_eq!(
        receipt["decisionObservations"],
        json!([{"kind":"contradictoryFlags","id":1,"path":paths[0],"packetPath":sidecar_path(&paths[0]),
                "rating":4,"privateFlag":"pick","legacyFlag":"pick","standardFlag":"reject",
                "effectiveSource":"private","priorFlag":"reject","appliedFlag":"pick"}]),
        "complete scalar positive: {receipt}"
    );
}

#[test]
fn explicit_read_legacy_alias_effective_source_is_not_private() {
    let packet = rdf_packet(&format!(
        r#"<rdf:Description rdf:about="" xmlns:standard="{DM}" xmp:Rating="4" ts:Pick="pick"><standard:pick>0</standard:pick></rdf:Description>"#
    ));
    let (receipt, paths) = one_packet_read(&packet, (Flag::Pick, 4));
    assert_eq!(
        receipt["decisionObservations"],
        json!([{"kind":"contradictoryFlags","id":1,"path":paths[0],"packetPath":sidecar_path(&paths[0]),
                "rating":4,"privateFlag":null,"legacyFlag":"pick","standardFlag":"none",
                "effectiveSource":"legacy","priorFlag":"reject","appliedFlag":"pick"}]),
        "a valid bound alias and absent private flag establish only the actual legacy effective source: {receipt}"
    );
}

/// Same genuine cap witness as the prior prepared RED, now a separate
/// independently runnable negative. The late second alias really exists;
/// the permissive singleton projection alone cannot establish authority.
#[test]
fn explicit_read_abstains_on_truncated_property_projection() {
    let plural = rdf_packet(&format!("{FIRST}{LATE}"));
    assert_eq!(lightcraft_meta::parse_xmp(&plural).unwrap().properties["xmpDM:pick"], vec!["-1".to_string(), "1".to_string()]);
    const KEY_LIMIT: usize = 1 << 20;
    let initial_bytes: usize = ["xmp:Rating", "lc:flag", "ts:Pick", "xmpDM:pick"].into_iter().map(str::len).sum();
    assert_eq!(initial_bytes, 34);
    let mut body = FIRST.to_owned();
    let padding = "p".repeat(1013);
    for i in 0..1023 {
        let name = format!("xmp:pad{i:04}{padding}");
        assert_eq!(name.len(), 1024);
        body.push_str(&format!(r#"<rdf:Description rdf:about="" {name}="1"/>"#));
    }
    let tail = format!("xmp:tail{}", "p".repeat(982));
    assert_eq!(initial_bytes + 1023 * 1024 + tail.len(), KEY_LIMIT);
    body.push_str(&format!(r#"<rdf:Description rdf:about="" {tail}="1"/>"#));
    body.push_str(LATE);
    let capped = rdf_packet(&body);
    assert!(capped.len() > KEY_LIMIT && capped.len() < KEY_LIMIT + (64 << 10));
    let projected = lightcraft_meta::parse_xmp(&capped).unwrap();
    assert_eq!(projected.properties[&tail], vec!["1".to_string()]);
    assert_eq!(projected.properties["xmpDM:pick"], vec!["-1".to_string()], "lossy scalar projection");
    let (receipt, _) = one_packet_read(&capped, (Flag::Pick, 4));
    assert_no_observations(&receipt, "bounded property projection lost the actual second assertion");
}

#[test]
fn explicit_read_strict_scope_controls_keep_legacy_mark_authority() {
    // Each has a uniquely valid legacy private Pick and positive Rating.
    // Malformed/unsupported standard proof is not a new read failure or a
    // winner. The actual applied mark stays Pick4 on each real read.
    let private = r#"rdf:about="" xmp:Rating="4" lc:flag="pick" ts:Pick="pick""#;
    let controls = [
        ("foreign", format!(r#"<rdf:Description {private} xmlns:dm="https://example.invalid/"><dm:pick>-1</dm:pick></rdf:Description>"#)),
        ("default attribute", format!(r#"<rdf:Description {private} xmlns="{DM}" pick="-1"/>"#)),
        ("nested", format!(r#"<rdf:Description {private} xmlns:dm="{DM}"><xmp:Fixture><dm:pick>-1</dm:pick></xmp:Fixture></rdf:Description>"#)),
        (
            "array",
            format!(r#"<rdf:Description {private} xmlns:dm="{DM}"><dm:pick><rdf:Bag><rdf:li>-1</rdf:li></rdf:Bag></dm:pick></rdf:Description>"#),
        ),
        ("resource instead of literal", format!(r#"<rdf:Description {private} xmlns:dm="{DM}"><dm:pick rdf:resource="-1"/></rdf:Description>"#)),
        (
            "duplicate identical aliases",
            format!(r#"{FIRST}<rdf:Description rdf:about="" xmlns:second="{DM}"><second:pick>-1</second:pick></rdf:Description>"#),
        ),
        (
            "different subject",
            format!(
                r#"<rdf:Description rdf:about="urn:fixture:one" xmp:Rating="4" lc:flag="pick" ts:Pick="pick"/><rdf:Description rdf:about="urn:fixture:two" xmlns:dm="{DM}"><dm:pick>-1</dm:pick></rdf:Description>"#
            ),
        ),
        ("unknown standard", format!(r#"<rdf:Description {private} xmlns:dm="{DM}"><dm:pick>unknown</dm:pick></rdf:Description>"#)),
    ];
    for (case, body) in controls {
        let (receipt, _) = one_packet_read(&rdf_packet(&body), (Flag::Pick, 4));
        assert_no_observations(&receipt, case);
    }
    let outside = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:lc="http://ns.lightcraft.app/lc/1.0/" xmlns:ts="https://teststrip.app/xmp/1.0/" xmlns:dm="{DM}"><rdf:Description dm:pick="-1"/><rdf:RDF><rdf:Description {private}/></rdf:RDF></x:xmpmeta>"#
    );
    let (receipt, _) = one_packet_read(&outside, (Flag::Pick, 4));
    assert_no_observations(&receipt, "out-of-RDF standard property");
    // A canonical-looking unbound prefix may be retained by the tolerant
    // projection; the physical mark still comes from real private metadata.
    let unbound = rdf_packet(&format!(r#"<rdf:Description {private} xmpDM:pick="-1"/>"#));
    let (receipt, _) = one_packet_read(&unbound, (Flag::Pick, 4));
    assert_no_observations(&receipt, "unbound canonical-looking QName");
}

#[test]
fn explicit_read_ordinary_authority_controls_are_not_contradictions() {
    let cases = [
        (
            "negative rating",
            format!(
                r#"<rdf:Description rdf:about="" xmlns:dm="{DM}" xmp:Rating="-1" lc:flag="pick" ts:Pick="pick"><dm:pick>0</dm:pick></rdf:Description>"#
            ),
            (Flag::Reject, 0),
        ),
        (
            "missing rating",
            format!(r#"<rdf:Description rdf:about="" xmlns:dm="{DM}" lc:flag="pick" ts:Pick="pick"><dm:pick>-1</dm:pick></rdf:Description>"#),
            (Flag::Pick, 1),
        ),
        (
            "empty private is legacy neutral",
            format!(
                r#"<rdf:Description rdf:about="" xmlns:dm="{DM}" xmp:Rating="4" lc:flag="" ts:Pick="pick"><dm:pick>-1</dm:pick></rdf:Description>"#
            ),
            (Flag::None, 4),
        ),
        (
            "standard only",
            format!(r#"<rdf:Description rdf:about="" xmlns:dm="{DM}" xmp:Rating="2"><dm:pick>-1</dm:pick></rdf:Description>"#),
            (Flag::Reject, 2),
        ),
        (
            "agreeing private and standard",
            format!(
                r#"<rdf:Description rdf:about="" xmlns:dm="{DM}" xmp:Rating="4" lc:flag="pick" ts:Pick="pick"><dm:pick>1</dm:pick></rdf:Description>"#
            ),
            (Flag::Pick, 4),
        ),
    ];
    for (case, body, applied) in cases {
        let (receipt, _) = one_packet_read(&rdf_packet(&body), applied);
        assert_no_observations(&receipt, case);
    }
}

#[test]
fn explicit_read_refused_sources_do_not_contribute_observations() {
    let conflict = complete_conflict(4, "pick", "-1");
    let ordinary = complete_conflict(2, "reject", "-1");
    let mut copy = ReadFixture::new("master.JPG", None, (Flag::Pick, 5), (Flag::Pick, 5));
    copy.copy_of = Some(PhotoId(3));
    let (receipt, _) = read_fixture(
        &[
            ReadFixture::new("ambiguous.JPG", Some(&conflict), (Flag::Reject, 1), (Flag::Reject, 1)),
            ReadFixture::new("ambiguous.JPG", None, (Flag::Pick, 5), (Flag::Pick, 5)),
            ReadFixture::new("master.JPG", Some(&ordinary), (Flag::None, 3), (Flag::Reject, 2)),
            copy,
            ReadFixture::new("sentinel.JPG", None, (Flag::None, 3), (Flag::None, 3)),
        ],
        &[1, 2, 4, 3],
        &[3],
        None,
    );
    let refused = receipt["failed"].as_array().unwrap();
    for (row, message) in refused.iter().zip(["claimed by independent photo records", "claimed by independent photo records", "virtual copy"]) {
        assert!(row["error"].as_str().unwrap().contains(message), "exact custody refusal: {row}");
    }
    assert_no_observations(&receipt, "independent same-path claims and virtual copy are failed targets, not evidence");
}
