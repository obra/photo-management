use super::*;

fn fixture_review() -> ReviewedInstall {
    ReviewedInstall { descriptor: DESCRIPTOR, source_commit: QUALIFIED_COMMIT, qualification_run: QUALIFICATION_RUN }
}

#[test]
fn exact_qualified_identity_is_not_installed_authority() {
    assert!(reviewed_identity(&fixture_review()));
    assert!(matches!(request_explicit_source(false), Err(Refusal::Consent)));
    assert!(matches!(request_explicit_source(true), Err(Refusal::Unqualified)));
    assert!(!lightcraft_semantic::production_available());
    assert!(matches!(authorize(true, None, || panic!("must not sample memory"), || panic!("must not acquire")), Err(Refusal::Unqualified)));
    let mut bad = fixture_review();
    bad.descriptor.tokenizer_revision = 1;
    assert!(matches!(authorize(true, Some(bad), || panic!("wrong descriptor"), || panic!("wrong descriptor")), Err(Refusal::Unqualified)));
    let mut bad = fixture_review();
    bad.descriptor.revision = "main";
    assert!(!reviewed_identity(&bad));
    let mut bad = fixture_review();
    bad.qualification_run = 1;
    assert!(!reviewed_identity(&bad));
    assert!(matches!(authorize(false, Some(fixture_review()), || panic!("no consent"), || panic!("no consent")), Err(Refusal::Consent)));
    assert!(matches!(authorize(true, Some(fixture_review()), || Err(Refusal::Memory), || panic!("no memory admission")), Err(Refusal::Memory)));
}

#[test]
fn model_memory_admission_refuses_unknown_low_and_overflow_before_acquire() {
    assert_eq!(memory_admission(None, Some(8 << 30), 1 << 30, true), Err(Refusal::Memory));
    assert_eq!(memory_admission(Some(7 << 30), Some(6 << 30), 1 << 30, true), Err(Refusal::Memory));
    assert_eq!(memory_admission(Some(16 << 30), Some(2 << 30), 1 << 30, true), Err(Refusal::Memory));
    assert_eq!(memory_admission(Some(16 << 30), None, 1 << 30, true), Err(Refusal::Memory));
    assert_eq!(memory_admission(Some(16 << 30), Some(4 << 30), u64::MAX, true), Err(Refusal::Memory));
    assert_eq!(memory_admission(Some(16 << 30), Some(4 << 30), 1 << 30, true), Ok(TWO_GIB));
    assert_eq!(memory_admission(Some(8 << 30), None, 1 << 30, false), Ok(TWO_GIB));
}

#[test]
fn mac_research_headroom_is_measured_not_product_floor_reduction() {
    let vm =
        "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free: 30000.\nPages speculative: 20000.\nFile-backed pages: 250000.\n";
    let total = 7u64 << 30;
    let estimate = mac_available_estimate(vm, total);
    assert_eq!(estimate, Some(260000 * 16384));
    let cache = 3u64 << 29;
    assert_eq!(memory_admission(Some(total), None, cache, false), Err(Refusal::Memory));
    assert_eq!(mac_research_admission(Some(total), estimate, cache, Some(1)), Some(TWO_GIB));
    assert!(mac_research_admission(Some(total), Some(3 << 30), cache, Some(1)).is_none());
    assert!(mac_research_admission(Some(total), estimate, cache, Some(2)).is_none());
    assert!(mac_research_admission(Some(total), None, cache, Some(1)).is_none());
    assert!(mac_research_admission(Some(total), estimate, cache, None).is_none());
    assert!(mac_research_admission(Some(5 << 30), estimate, cache, Some(1)).is_none());
    assert!(mac_available_estimate(&format!("{vm}Pages free: 5.\n"), total).is_none());
    assert!(mac_available_estimate("missing", total).is_none());
}
