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
