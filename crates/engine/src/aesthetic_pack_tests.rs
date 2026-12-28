use super::*;
use crate::tests::TestDir;
use serde_json::{Value, json};
use std::cell::Cell;
use std::os::unix::fs::symlink;

// The literal standard fixture/digest from lightcraft-faces::hash::tests,
// NOT a newly computed hash of a model or photograph. Only private inner
// backend tests use this descriptor and a fake native self test.
const FIXTURE_TRUST: TrustedModel = TrustedModel {
    size_bytes: 3,
    sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    build_revision: "1111111111111111111111111111111111111111",
};
const ACCEPTED_AT: u64 = 1_800_000_000;

fn make_pack(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::write(path.join("model.onnx"), b"abc").unwrap();
    fs::write(path.join("aesthetic-model.json"), serde_json::to_vec(&FIXTURE_TRUST.manifest()).unwrap()).unwrap();
    let p = Provenance {
        model_id: MODEL_ID.into(),
        source_repository: SOURCE_REPOSITORY.into(),
        source_revision: SOURCE_REVISION.into(),
        source_path: SOURCE_PATH.into(),
        converter: CONVERTER.into(),
        build_revision: FIXTURE_TRUST.build_revision.into(),
        workflow_run: 42,
    };
    fs::write(path.join("PROVENANCE.json"), serde_json::to_vec(&p).unwrap()).unwrap();
    fs::write(path.join("LICENSE-APACHE"), b"Apache License\nVersion 2.0\nCopyright 2018 idealo internet GmbH").unwrap();
    fs::write(path.join("NOTICE"), b"Fixture only. idealo / AVA provenance. Conversion modified.").unwrap();
}

fn mutate(path: &Path, key: &str, value: Value) {
    let mut record: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    record[key] = value;
    fs::write(path, serde_json::to_vec(&record).unwrap()).unwrap();
}

fn no_stage(model_dir: &Path) -> bool {
    !model_dir.exists() || fs::read_dir(model_dir).unwrap().next().is_none()
}

#[test]
fn unqualified_production_and_disabled_model_do_not_touch_paths() {
    let tmp = TestDir::new("aesthetic-pack-default");
    let source = tmp.join("missing-source");
    let destination = tmp.join("not-created");
    let cancel = AtomicBool::new(false);
    assert!(!qualification_available());
    assert!(matches!(install_local_pack(&source, &destination, true, ACCEPTED_AT, &cancel), Err(PackError::Unqualified)));
    assert!(!destination.exists());
    // Off is independent of availability, filesystem and even cancellation.
    cancel.store(true, Ordering::Relaxed);
    assert!(matches!(load_for_explicit_enable(&destination, false, &cancel), Ok(None)));
    assert!(matches!(load_for_explicit_enable(&destination, true, &cancel), Err(PackError::Unqualified)));
    assert!(!destination.exists());
}

#[test]
fn denied_consent_untrusted_or_cancelled_pack_never_opens_or_stages() {
    let tmp = TestDir::new("aesthetic-pack-denied");
    let src = tmp.join("absent");
    let dst = tmp.join("not-created");
    let test_calls = Cell::new(0);
    let self_test = |_: &[u8]| {
        test_calls.set(test_calls.get() + 1);
        Ok(())
    };
    let cancel = AtomicBool::new(false);
    assert!(matches!(install_inner(Some(FIXTURE_TRUST), &src, &dst, false, ACCEPTED_AT, &cancel, self_test), Err(PackError::Consent)));
    assert!(matches!(install_inner(Some(FIXTURE_TRUST), &src, &dst, true, 0, &cancel, self_test), Err(PackError::Consent)));
    assert!(matches!(install_inner(None, &src, &dst, true, ACCEPTED_AT, &cancel, self_test), Err(PackError::Unqualified)));
    let bad_trust = TrustedModel { sha256: "not-a-digest", ..FIXTURE_TRUST };
    assert!(matches!(install_inner(Some(bad_trust), &src, &dst, true, ACCEPTED_AT, &cancel, self_test), Err(PackError::Unqualified)));
    cancel.store(true, Ordering::Relaxed);
    assert!(matches!(install_inner(Some(FIXTURE_TRUST), &src, &dst, true, ACCEPTED_AT, &cancel, self_test), Err(PackError::Cancelled)));
    assert!(!dst.exists());
    assert_eq!(test_calls.get(), 0);
}

#[test]
fn accepted_known_pack_publishes_complete_receipt_but_never_enables_or_replaces() {
    let tmp = TestDir::new("aesthetic-pack-accept");
    let src = tmp.join("pack");
    make_pack(&src);
    let dst = tmp.join("installed");
    let calls = Cell::new(0);
    let cancel = AtomicBool::new(false);
    let receipt = install_inner(Some(FIXTURE_TRUST), &src, &dst, true, ACCEPTED_AT, &cancel, |_| {
        calls.set(calls.get() + 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(calls.get(), 1);
    assert_eq!(receipt.accepted_at, ACCEPTED_AT);
    assert_eq!(receipt.model.model_id, MODEL_ID);
    assert_eq!(receipt.model.preprocess_revision, PREPROCESS_REV);
    assert_eq!(receipt.workflow_run, 42);
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
    let installed = dst.join(PLACE);
    assert_eq!(fs::read_dir(&installed).unwrap().count(), 6);
    assert!(installed.join(RECEIPT).is_file());
    assert!(!dst.join("settings.json").exists(), "installation never enables the feature");
    assert!(verified_installed(FIXTURE_TRUST, &dst, &cancel).is_ok());
    // A private synthetic acceptance is not a production model trust source.
    assert!(matches!(load_for_explicit_enable(&dst, false, &cancel), Ok(None)));
    assert!(matches!(load_for_explicit_enable(&dst, true, &cancel), Err(PackError::Unqualified)));
    // Different claimed build run: trusted model is same, but an existing
    // accepted installation cannot be replaced, even by another valid pack.
    mutate(&src.join("PROVENANCE.json"), "workflowRun", json!(43));
    assert!(matches!(install_inner(Some(FIXTURE_TRUST), &src, &dst, true, ACCEPTED_AT + 1, &cancel, |_| Ok(())), Err(PackError::AlreadyInstalled)));
    let old: Receipt = serde_json::from_slice(&fs::read(installed.join(RECEIPT)).unwrap()).unwrap();
    assert_eq!(old.workflow_run, 42);
    assert_eq!(old.accepted_at, ACCEPTED_AT);
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
    assert!(verified_installed(FIXTURE_TRUST, &dst, &cancel).is_ok());
}

#[test]
fn pack_manifest_cannot_choose_model_version_source_length_or_trust() {
    let tmp = TestDir::new("aesthetic-pack-manifest");
    let cancel = AtomicBool::new(false);
    let mutations = [
        ("modelId", json!("../elsewhere")),
        ("packVersion", json!(2)),
        ("modelVersion", json!("future")),
        ("preprocessRevision", json!(99)),
        ("sourceRepository", json!("https://example.invalid")),
        ("sourceRevision", json!("not-approved")),
        ("sourcePath", json!("foreign.hdf5")),
        ("modelBytes", json!(4)),
        ("sha256", json!("0000000000000000000000000000000000000000000000000000000000000000")),
        ("licence", json!("MIT")),
        ("unexpected", json!(true)),
    ];
    for (i, (key, value)) in mutations.into_iter().enumerate() {
        let src = tmp.join(format!("pack-{i}"));
        make_pack(&src);
        mutate(&src.join("aesthetic-model.json"), key, value);
        let dst = tmp.join(format!("not-created-{i}"));
        let calls = Cell::new(0);
        let result = install_inner(Some(FIXTURE_TRUST), &src, &dst, true, ACCEPTED_AT, &cancel, |_| {
            calls.set(calls.get() + 1);
            Ok(())
        });
        assert!(result.is_err(), "accepted forged {key}");
        assert_eq!(calls.get(), 0);
        assert!(!dst.exists());
    }
}

#[test]
fn provenance_cannot_replace_converter_source_or_build_revision() {
    let tmp = TestDir::new("aesthetic-pack-provenance");
    let cancel = AtomicBool::new(false);
    let mutations = [
        ("modelId", json!("other")),
        ("sourceRepository", json!("https://example.invalid")),
        ("sourceRevision", json!("other")),
        ("sourcePath", json!("foreign")),
        ("converter", json!("foreign")),
        ("buildRevision", json!("2222222222222222222222222222222222222222")),
        ("workflowRun", json!(0)),
        ("unexpected", json!({})),
    ];
    for (i, (key, value)) in mutations.into_iter().enumerate() {
        let src = tmp.join(format!("pack-{i}"));
        make_pack(&src);
        mutate(&src.join("PROVENANCE.json"), key, value);
        let dst = tmp.join(format!("not-created-{i}"));
        assert!(install_inner(Some(FIXTURE_TRUST), &src, &dst, true, ACCEPTED_AT, &cancel, |_| Ok(())).is_err(), "accepted forged {key}");
        assert!(!dst.exists());
    }
}

#[test]
fn malformed_extra_missing_nonregular_and_symlink_packs_refused_before_staging() {
    let tmp = TestDir::new("aesthetic-pack-invalid");
    let cancel = AtomicBool::new(false);
    let cases = [
        "extra",
        "missing",
        "badjson",
        "badnotice",
        "badlicence",
        "badlength",
        "longmodel",
        "symlinkfile",
        "hardlink",
        "directory",
        "symlinkroot",
        "trailing-symlinkroot",
    ];
    for (i, case) in cases.into_iter().enumerate() {
        let mut src = tmp.join(format!("pack-{i}"));
        make_pack(&src);
        match case {
            "extra" => fs::write(src.join("unexpected.bin"), b"fixture").unwrap(),
            "missing" => fs::remove_file(src.join("NOTICE")).unwrap(),
            "badjson" => fs::write(src.join("aesthetic-model.json"), b"{").unwrap(),
            "badnotice" => fs::write(src.join("NOTICE"), [0xff]).unwrap(),
            "badlicence" => fs::write(src.join("LICENSE-APACHE"), b"not the requisite Apache label").unwrap(),
            "badlength" => fs::write(src.join("model.onnx"), b"ab").unwrap(),
            "longmodel" => fs::write(src.join("model.onnx"), b"abcd").unwrap(),
            "symlinkfile" => {
                let target = tmp.join("outside-fixture");
                fs::write(&target, b"abc").unwrap();
                fs::remove_file(src.join("model.onnx")).unwrap();
                symlink(&target, src.join("model.onnx")).unwrap();
            }
            "hardlink" => {
                let target = tmp.join("hardlink-fixture");
                fs::write(&target, b"abc").unwrap();
                fs::remove_file(src.join("model.onnx")).unwrap();
                fs::hard_link(&target, src.join("model.onnx")).unwrap();
            }
            "directory" => {
                fs::remove_file(src.join("NOTICE")).unwrap();
                fs::create_dir(src.join("NOTICE")).unwrap();
            }
            "symlinkroot" | "trailing-symlinkroot" => {
                let link = tmp.join(format!("pack-link-{i}"));
                symlink(&src, &link).unwrap();
                src = if case == "trailing-symlinkroot" { std::path::PathBuf::from(format!("{}/", link.display())) } else { link };
            }
            _ => panic!("test case missing"),
        }
        let dst = tmp.join(format!("not-created-{i}"));
        let calls = Cell::new(0);
        let result = install_inner(Some(FIXTURE_TRUST), &src, &dst, true, ACCEPTED_AT, &cancel, |_| {
            calls.set(calls.get() + 1);
            Ok(())
        });
        assert!(result.is_err(), "accepted {case}");
        assert_eq!(calls.get(), 0);
        assert!(!dst.exists(), "staged malformed pack {case}");
    }
}

#[test]
fn standard_model_integrity_selftest_and_late_cancellation_gate_atomic_receipt() {
    let tmp = TestDir::new("aesthetic-pack-gates");
    let src = tmp.join("pack");
    make_pack(&src);
    let dst = tmp.join("installed");
    let cancel = AtomicBool::new(false);
    let calls = Cell::new(0);
    // Same-length invalid standard fixture; pack still claims trusted abc.
    fs::write(src.join("model.onnx"), b"abd").unwrap();
    let result = install_inner(Some(FIXTURE_TRUST), &src, &dst, true, ACCEPTED_AT, &cancel, |_| {
        calls.set(calls.get() + 1);
        Ok(())
    });
    assert!(matches!(result, Err(PackError::Integrity)));
    assert_eq!(calls.get(), 0);
    assert!(no_stage(&dst));
    fs::write(src.join("model.onnx"), b"abc").unwrap();
    // The stub's known test identity does not make a non-graph into a
    // real accepted model at the native self-test boundary.
    assert!(matches!(self_test_model(b"abc", &cancel), Err(PackError::Model(_))));
    let result =
        install_inner(Some(FIXTURE_TRUST), &src, &dst, true, ACCEPTED_AT, &cancel, |_| Err(PackError::Model("fixture self-test failed".into())));
    assert!(matches!(result, Err(PackError::Model(_))));
    assert!(no_stage(&dst));
    let result = install_inner(Some(FIXTURE_TRUST), &src, &dst, true, ACCEPTED_AT, &cancel, |_| {
        cancel.store(true, Ordering::Relaxed);
        Ok(())
    });
    assert!(matches!(result, Err(PackError::Cancelled)));
    assert!(no_stage(&dst));
    assert!(!dst.join(PLACE).exists());
}

#[test]
fn destination_symlink_and_existing_model_path_are_never_replaced() {
    let tmp = TestDir::new("aesthetic-pack-destination");
    let src = tmp.join("pack");
    make_pack(&src);
    let other = tmp.join("other");
    fs::create_dir(&other).unwrap();
    let dst = tmp.join("dest-link");
    symlink(&other, &dst).unwrap();
    let cancel = AtomicBool::new(false);
    assert!(install_inner(Some(FIXTURE_TRUST), &src, &dst, true, ACCEPTED_AT, &cancel, |_| Ok(())).is_err());
    assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
    let dst2 = tmp.join("local-models");
    fs::create_dir(&dst2).unwrap();
    symlink(&other, dst2.join(PLACE)).unwrap();
    assert!(install_inner(Some(FIXTURE_TRUST), &src, &dst2, true, ACCEPTED_AT, &cancel, |_| Ok(())).is_err());
    assert!(fs::symlink_metadata(dst2.join(PLACE)).unwrap().file_type().is_symlink());
    assert_eq!(fs::read_dir(&dst2).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
}

#[test]
fn installed_model_requires_compatible_receipt_and_revalidates_the_selected_payload() {
    let tmp = TestDir::new("aesthetic-pack-receipt");
    let src = tmp.join("pack");
    make_pack(&src);
    let dst = tmp.join("installed");
    let cancel = AtomicBool::new(false);
    let receipt = install_inner(Some(FIXTURE_TRUST), &src, &dst, true, ACCEPTED_AT, &cancel, |_| Ok(())).unwrap();
    let installed = dst.join(PLACE);
    let path = installed.join(RECEIPT);
    for (key, value) in [
        ("receiptVersion", json!(2)),
        ("acceptedAt", json!(0)),
        ("selfTestRevision", json!(2)),
        ("buildRevision", json!("foreign")),
        ("workflowRun", json!(43)),
        ("enabled", json!(true)),
    ] {
        fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        mutate(&path, key, value);
        assert!(verified_installed(FIXTURE_TRUST, &dst, &cancel).is_err(), "accepted receipt with forged {key}");
    }
    fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
    assert!(verified_installed(FIXTURE_TRUST, &dst, &cancel).is_ok());
    fs::write(installed.join("model.onnx"), b"abd").unwrap();
    assert!(matches!(verified_installed(FIXTURE_TRUST, &dst, &cancel), Err(PackError::Integrity)));
    fs::remove_file(&path).unwrap();
    assert!(verified_installed(FIXTURE_TRUST, &dst, &cancel).is_err());
}

#[test]
fn abandoned_stage_name_cannot_publish_or_remove_an_unrelated_directory() {
    let tmp = TestDir::new("aesthetic-pack-stage-identity");
    let src = tmp.join("pack");
    make_pack(&src);
    let dst = tmp.join("models");
    fs::create_dir(&dst).unwrap();
    let root = open_dir(&dst).unwrap();
    let stage = Stage::create(&root).unwrap();
    let opened_name = dst.join(&stage.name);
    let parked = dst.join("parked-owned-stage");
    let cancel = AtomicBool::new(false);
    let pack = read_pack(&open_dir(&src).unwrap(), FIXTURE_TRUST, false).unwrap();
    stage_pack(&stage, &pack, &cancel).unwrap();
    let receipt = Receipt {
        receipt_version: RECEIPT_VERSION,
        accepted_at: ACCEPTED_AT,
        model: FIXTURE_TRUST.manifest(),
        build_revision: FIXTURE_TRUST.build_revision.into(),
        workflow_run: 42,
        self_test_revision: SELF_TEST_REVISION,
    };
    fs::rename(&opened_name, &parked).unwrap();
    fs::create_dir(&opened_name).unwrap();
    fs::write(opened_name.join("unrelated-fixture"), b"not our staging directory").unwrap();
    assert!(matches!(stage.publish(&receipt, &cancel), Err(PackError::Invalid(_))));
    assert!(!dst.join(PLACE).exists());
    assert!(opened_name.join("unrelated-fixture").is_file());
    assert_eq!(fs::read_dir(&parked).unwrap().count(), 0);
}
