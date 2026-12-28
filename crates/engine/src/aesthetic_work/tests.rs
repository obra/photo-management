use super::*;
use lightcraft_catalog::PhotoId;
use lightcraft_preview::Hash128;
use lightcraft_reads::Source;
use std::sync::Arc;

fn model() -> ModelIdentity {
    ModelIdentity { id: "nima-fixture-v1", preprocess_rev: 1 }
}
fn future_model() -> ModelIdentity {
    ModelIdentity { id: "other-fixture-v1", preprocess_rev: 1 }
}
fn recipe(member: u64, recipe: u128) -> SurveyRecipe {
    SurveyRecipe { member: PhotoId(member), key: Hash128(recipe) }
}
fn render(member: u64, stamp: u128, source: KnownSource) -> CanonicalRender {
    CanonicalRender { recipe: recipe(member, stamp), source, dimensions: [2048, 1024], format_rev: CANONICAL_RENDER_REV }
}
fn key(exposure: u64, member: u64, stamp: u128, m: ModelIdentity) -> CacheKey {
    CacheKey::new(PhotoId(exposure), render(member, stamp, KnownSource::File), m)
}

#[test]
fn canonical_receipt_excludes_unknown_standin_and_viewport_full() {
    let r = recipe(7, 17);
    let q = crate::survey::Quality::Decision;
    let ev = Some(CanonicalEvidence::JpegRoundTrip);
    assert!(CanonicalRender::from_survey_cull(r, Source::Unknown, q, [2048, 1024], ev).is_none());
    assert!(CanonicalRender::from_survey_cull(r, Source::File, crate::survey::Quality::StandIn, [2048, 1024], ev).is_none());
    assert!(CanonicalRender::from_survey_cull(r, Source::File, q, [2048, 1024], None).is_none());
    assert!(CanonicalRender::from_survey_cull(r, Source::Render, crate::survey::Quality::Full, [4096, 2048], ev).is_none());
    assert!(CanonicalRender::from_survey_cull(r, Source::File, q, [0, 1024], ev).is_none());
    let original = CanonicalRender::from_survey_cull(r, Source::Preview, q, [2048, 1024], ev);
    let reopened = CanonicalRender::from_survey_cull(r, Source::Preview, q, [2048, 1024], Some(CanonicalEvidence::KeptPack));
    assert!(original.is_some());
    assert_eq!(original, reopened); // same canonical pixels, cold/warm provenance
    assert!(ModelIdentity::new("", 1).is_none());
    assert!(ModelIdentity::new("nima", 0).is_none());
}

#[test]
fn cache_key_changes_with_physical_member_recipe_source_model_and_dimensions() -> Result<(), &'static str> {
    let m = model();
    let a = key(7, 7, 17, m);
    assert_ne!(a, key(7, 8, 17, m)); // RAW/JPEG selected physical member
    assert_ne!(a, key(7, 7, 18, m)); // current survey recipe
    assert_ne!(a, key(8, 7, 17, m)); // different canonical exposure
    assert_ne!(a, key(7, 7, 17, future_model()));
    let m2 = ModelIdentity::new("nima-fixture-v1", 2).ok_or("fixture model")?;
    assert_ne!(a, key(7, 7, 17, m2));
    assert_ne!(a, CacheKey::new(PhotoId(7), render(7, 17, KnownSource::Developed), m));
    let changed = CanonicalRender::from_survey_cull(
        recipe(7, 17),
        Source::File,
        crate::survey::Quality::Decision,
        [2048, 1536],
        Some(CanonicalEvidence::KeptPack),
    )
    .ok_or("expected test fixture/result")?;
    assert_ne!(a, CacheKey::new(PhotoId(7), changed, m));
    Ok(())
}

#[test]
fn receipts_require_current_library_model_activation_and_exact_authoritative_key() -> Result<(), &'static str> {
    let m = model();
    let library = Arc::new(());
    let scope = ActiveScope::new(library.clone(), m);
    let a = key(1, 1, 19, m);
    let b = key(2, 2, 20, m);
    let mut work = WorkQueue::default();
    assert_eq!(work.enqueue(Some(&scope), a, true), Offer::Queued);
    let job = work.take_next().ok_or("expected test fixture/result")?;
    assert_eq!(job.disposition(Some(&scope), Some(a), Some(a)), Disposition::Display);
    assert_eq!(job.disposition(Some(&scope), Some(a), Some(b)), Disposition::CacheOnly);
    assert_eq!(job.disposition(Some(&scope), Some(b), Some(b)), Disposition::Discard);
    assert_eq!(job.disposition(Some(&scope), None, Some(a)), Disposition::Discard); // deleted or no canonical render
    assert_eq!(job.disposition(None, Some(a), Some(a)), Disposition::Discard); // disabled
    let other = ActiveScope::new(Arc::new(()), m);
    assert_eq!(job.disposition(Some(&other), Some(a), Some(a)), Disposition::Discard);
    let reenabled = ActiveScope::new(library.clone(), m);
    assert_eq!(job.disposition(Some(&reenabled), Some(a), Some(a)), Disposition::Discard);
    let different = ActiveScope::new(library, future_model());
    assert_eq!(job.disposition(Some(&different), Some(a), Some(a)), Disposition::Discard);
    assert_eq!(job.disposition(Some(&scope), Some(key(1, 1, 21, m)), Some(a)), Disposition::Discard); // recipe drift
    Ok(())
}

#[test]
fn bounded_pending_deduplicates_prioritizes_and_does_not_release_foreign_flight() -> Result<(), &'static str> {
    let m = model();
    let scope = ActiveScope::new(Arc::new(()), m);
    let mut work = WorkQueue::default();
    let first = key(1, 1, 1, m);
    assert_eq!(work.enqueue(None, first, true), Offer::Disabled);
    assert_eq!(work.enqueue(Some(&scope), key(1, 1, 1, future_model()), true), Offer::WrongModel);
    assert_eq!(work.enqueue(Some(&scope), first, false), Offer::Queued);
    let old = work.take_next().ok_or("expected test fixture/result")?;
    assert!(work.take_next().is_none());
    assert_eq!(work.enqueue(Some(&scope), first, true), Offer::Duplicate);
    for i in 2..=MAX_PENDING as u64 + 1 {
        assert_eq!(work.enqueue(Some(&scope), key(i, i, u128::from(i), m), false), Offer::Queued);
    }
    assert_eq!(work.pending_len(), MAX_PENDING);
    let visible = key(3, 3, 3, m); // promote existing, no duplicate
    assert_eq!(work.enqueue(Some(&scope), visible, true), Offer::Promoted);
    assert_eq!(work.pending_len(), MAX_PENDING);
    let extra = key(90, 90, 90, m);
    assert_eq!(work.enqueue(Some(&scope), extra, false), Offer::Full);
    let result = work.enqueue(Some(&scope), extra, true);
    assert!(matches!(result, Offer::Evicted(_)));
    assert_eq!(work.pending_len(), MAX_PENDING);
    assert!(work.complete(&old));
    let fresh = work.take_next().ok_or("expected test fixture/result")?;
    assert_eq!(fresh.cache_key(), extra);
    assert!(!work.complete(&old)); // old completion can't release fresh slot
    assert!(work.in_flight());
    assert!(work.complete(&fresh));
    Ok(())
}

#[test]
fn scope_retirement_drops_pending_but_keeps_one_running_slot_until_completion() -> Result<(), &'static str> {
    let m = model();
    let lib = Arc::new(());
    let first = ActiveScope::new(lib.clone(), m);
    let second = ActiveScope::new(lib, m);
    let a = key(1, 1, 1, m);
    let b = key(2, 2, 2, m);
    let mut w = WorkQueue::default();
    assert_eq!(w.enqueue(Some(&first), a, true), Offer::Queued);
    let old = w.take_next().ok_or("expected test fixture/result")?;
    assert_eq!(w.enqueue(Some(&first), b, false), Offer::Queued);
    w.retire_pending(None);
    assert_eq!(w.pending_len(), 0);
    assert!(w.in_flight());
    assert_eq!(w.enqueue(Some(&second), a, true), Offer::Queued);
    assert!(w.take_next().is_none()); // no worker pileup on enable/disable/library switch
    assert_eq!(old.disposition(Some(&second), Some(a), Some(a)), Disposition::Discard);
    assert!(w.complete(&old));
    let new = w.take_next().ok_or("expected test fixture/result")?;
    assert!(!w.complete(&old));
    assert_eq!(new.disposition(Some(&second), Some(a), Some(a)), Disposition::Display);
    assert!(w.complete(&new));
    Ok(())
}
