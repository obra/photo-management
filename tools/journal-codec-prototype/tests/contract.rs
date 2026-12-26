use base64::{Engine as _, engine::general_purpose::STANDARD};
use flate2::{Compression, write::ZlibEncoder};
use std::io::Write;
use teststrip_journal_codec_prototype::{CAP, Error, VersionGate, decode, encode, record, replay_sequence};

fn body(n: usize) -> String {
    format!(r#"{{"op":"addPhoto","photo":{{"id":1,"note":"{}"}}}}"#, "x".repeat(n))
}
fn known(v: &serde_json::Value) -> bool {
    matches!(v.get("op").and_then(|v| v.as_str()), Some("addPhoto" | "setRating" | "setDevelop")) || v.get("settings").is_some()
}
fn compressed(s: &str) -> Vec<u8> {
    let mut e = ZlibEncoder::new(Vec::new(), Compression::new(3));
    e.write_all(s.as_bytes()).unwrap();
    e.finish().unwrap()
}
fn envelope(codec: &str, n: usize, data: &[u8]) -> String {
    serde_json::json!({"codec":codec,"n":n,"data":STANDARD.encode(data)}).to_string()
}
fn line(seq: u64, codec: &str, n: usize, data: &[u8]) -> String {
    record(seq, &envelope(codec, n, data))
}

#[test]
fn explicit_durable_v1005_or_plain() {
    let b = body(1200);
    for gate in [VersionGate { durable_snapshot: 1004, opt_in: true }, VersionGate { durable_snapshot: 1005, opt_in: false }] {
        assert_eq!(encode(9, &b, gate).unwrap(), record(9, &b));
    }
    let gate = VersionGate { durable_snapshot: 1005, opt_in: true };
    let compressed = encode(9, &b, gate).unwrap();
    assert!(compressed.len() < record(9, &b).len());
    assert_eq!(decode(&compressed, 1004, known), Err(Error::Newer(9)));
    let (seq, value) = decode(&compressed, 1005, known).unwrap();
    assert_eq!(seq, 9);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&value).unwrap(), serde_json::from_str::<serde_json::Value>(&b).unwrap());
    assert!(VersionGate::reader_accepts(1004, 1004));
    assert!(!VersionGate::reader_accepts(1004, 1005));
}

#[test]
fn cap_and_small_body_fallback() {
    let gate = VersionGate { durable_snapshot: 1005, opt_in: true };
    let small = r#"{"op":"setRating","id":1,"rating":3}"#;
    assert_eq!(encode(1, small, gate).unwrap(), record(1, small));
    let n = CAP - body(0).len();
    let exact = body(n);
    let encoded = encode(1, &exact, gate).unwrap();
    assert!(encoded.len() < exact.len());
    assert_eq!(decode(&encoded, 1005, known).unwrap().0, 1);
    let big = body(n + 1);
    assert_eq!(encode(2, &big, gate).unwrap(), record(2, &big));
    assert!(decode(&record(2, &big), 1005, known).is_ok());
}

#[test]
fn malformed_protected_not_bad_tail() {
    let b = body(900);
    let z = compressed(&b);
    let mut extra = z.clone();
    extra.push(0);
    let mut both = z.clone();
    both.extend(&z);
    for l in [
        line(1, "zlib3-v1", b.len() - 1, &z),
        line(1, "zlib3-v1", b.len() + 1, &z),
        line(1, "zlib3-v1", CAP + 1, &z),
        line(1, "zlib3-v1", b.len(), &z[..z.len() - 1]),
        line(1, "zlib3-v1", b.len(), &extra),
        line(1, "zlib3-v1", b.len(), &both),
        line(1, "zlib3-v1", 1, &compressed("x")),
        record(1, r#"{"codec":"zlib3-v1","n":true,"data":"a"}"#),
        record(1, r#"{"codec":"zlib3-v1","n":4,"data":"!!"}"#),
        record(1, r#"{"codec":"zlib3-v1","n":4,"data":"AAAA","extra":0}"#),
    ] {
        assert!(matches!(decode(&l, 1005, known), Err(Error::ProtectedDamage(1))), "{l:.80}");
    }
    assert!(matches!(decode(&record(1, &envelope("zlib3-v1", 1, &z))[..15], 1005, known), Err(Error::Bad)));
}

#[test]
fn unknown_codec_and_decoded_op_are_newer() {
    let b = body(800);
    let z = compressed(&b);
    assert_eq!(decode(&line(8, "zlib3-v2", b.len(), &z), 1005, known), Err(Error::Newer(8)));
    let future = r#"{"op":"futureChange"}"#;
    assert_eq!(decode(&line(9, "zlib3-v1", future.len(), &compressed(future)), 1005, known), Err(Error::Newer(9)));
    assert_eq!(decode(&record(10, future), 1005, known), Err(Error::Newer(10)));
}

#[test]
fn mixed_sequence_and_old_framing() {
    let b = body(900);
    let gate = VersionGate { durable_snapshot: 1005, opt_in: true };
    let l1 = record(1, &b);
    let l2 = encode(2, &b, gate).unwrap();
    let l3 = record(3, r#"{"op":"setRating","id":1,"rating":5}"#);
    assert_eq!(replay_sequence([l1.as_str(), l2.as_str(), l3.as_str()], 1005, known), Ok(3));
    assert_eq!(replay_sequence([l1.as_str(), l3.as_str()], 1005, known), Err(Error::Gap(3)));
    assert_eq!(replay_sequence([l1.as_str(), l1.as_str(), l2.as_str()], 1005, known), Ok(2));
    assert_eq!(decode(l1.trim_end_matches('\n'), 1005, known).unwrap().0, 1);
}

#[test]
fn wire_budget_and_crc_valid_duplicate_fields() {
    let overlong = format!(r#"{{"codec":"zlib3-v1","n":1,"data":"{}"}}"#, "A".repeat(2 * CAP));
    assert_eq!(decode(&record(4, &overlong), 1005, known), Err(Error::ProtectedDamage(4)));
    let duplicate = r#"{"codec":"zlib3-v1","n":1,"n":2,"data":"AAAA"}"#;
    assert_eq!(decode(&record(4, duplicate), 1005, known), Err(Error::ProtectedDamage(4)));
    // Genuine framing failure is not a CRC-valid protected damage.
    assert_eq!(decode(r#"{"seq":4,"crc":0,"op":{"codec":"zlib3-v1","n":1,"data":"AAAA"}}"#, 1005, known), Err(Error::Bad));
}

#[test]
fn shared_body_semantics_and_unsupported_writer_version() {
    let b = format!(r#"{{"settings":[{{"note":"{}"}}],"op":{{"op":"setDevelop","id":1,"settings":0}}}}"#, "x".repeat(800));
    let line = encode(7, &b, VersionGate { durable_snapshot: 1005, opt_in: true }).unwrap();
    assert!(line.contains("\"codec\":\"zlib3-v1\""));
    let (_, decoded) = decode(&line, 1005, known).unwrap();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&decoded).unwrap(), serde_json::from_str::<serde_json::Value>(&b).unwrap());
    assert_eq!(encode(7, &b, VersionGate { durable_snapshot: 1006, opt_in: true }), Err(Error::Newer(7)));
}

#[test]
fn level_one_and_thresholds_share_bounded_reader() {
    use teststrip_journal_codec_prototype::{Level, Policy, encode_with_policy};
    let gate = VersionGate { durable_snapshot: 1005, opt_in: true };
    let b = body(2200);
    let fast = Policy { level: Level::One, min_body: 512, min_savings_percent: 0 };
    let line = encode_with_policy(5, &b, gate, fast).unwrap();
    assert!(line.contains("\"codec\":\"zlib1-v1\""));
    assert_eq!(decode(&line, 1004, known), Err(Error::Newer(5)));
    assert_eq!(decode(&line, 1005, known).unwrap().0, 5);
    let fast_size = Policy { min_body: 4096, ..fast };
    assert_eq!(encode_with_policy(5, &b, gate, fast_size).unwrap(), record(5, &b));
    let impossible = Policy { min_savings_percent: 100, ..fast };
    assert_eq!(encode_with_policy(5, &b, gate, impossible).unwrap(), record(5, &b));
    let old = VersionGate { durable_snapshot: 1004, opt_in: true };
    assert_eq!(encode_with_policy(5, &b, old, fast).unwrap(), record(5, &b));
    let truncated = compressed(&b);
    assert_eq!(decode(&self::line(5, "zlib1-v1", b.len(), &truncated[..truncated.len() - 1]), 1005, known), Err(Error::ProtectedDamage(5)));
}
