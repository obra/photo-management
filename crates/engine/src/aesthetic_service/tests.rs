use super::*;
use crate::survey::Quality;
use lightcraft_catalog::{Op, Photo, PhotoId, Source as Origin};
use lightcraft_faces::aesthetic::read_logits;
use lightcraft_raster::Rgba8;
use lightcraft_reads::Source;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

fn catalog() -> Result<Catalog, String> {
    let mut c = Catalog::new();
    for (id, name) in [(1, "a.jpg"), (2, "b.jpg")] {
        let p = Photo::new(PhotoId(id), Origin::File { path: format!("/authored/{name}") }, name, "JPEG", 1024, 768, "2026-01-01T00:00:00");
        c.apply(Op::AddPhoto { photo: Box::new(p) }).map_err(|e| e.to_string())?;
    }
    Ok(c)
}

fn model() -> Result<ModelIdentity, String> {
    ModelIdentity::new("test-model-v1", 1).ok_or_else(|| "fixture model".into())
}

fn candidate(service: &Service, catalog: &Catalog, id: PhotoId, source: Source) -> Result<Attempt, String> {
    let recipe = Target::of(catalog, id).ok_or("fixture target")?.recipe;
    let i = service.interest(id, recipe.key()).ok_or("fixture interest")?;
    let img = Rgba8 { width: 1, height: 1, data: vec![[10, 20, 30, 255]] };
    Ok(i.prepare(&img, source, Quality::Full, Some(CanonicalEvidence::JpegRoundTrip)))
}

fn until(mut predicate: impl FnMut() -> bool) -> Result<(), String> {
    let start = Instant::now();
    while !predicate() {
        if start.elapsed() > Duration::from_secs(10) {
            return Err("worker did not complete".into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

#[test]
fn inactive_exact_receipt_may_cache_but_never_display_on_another_member() -> Result<(), String> {
    let c = catalog()?;
    let lib = Arc::new(());
    let activity = crate::activity::Activity::default();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release = Mutex::new(release_rx);
    let mut service = Service::default();
    service.set_test_model(
        model()?,
        Arc::new(move |_| {
            started_tx.send(()).map_err(|e| e.to_string())?;
            release.lock().map_err(|e| e.to_string())?.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?
        }),
    );
    service.request(&c, &lib, Some(PhotoId(1)));
    let a = candidate(&service, &c, PhotoId(1), Source::File)?;
    service.receive(&c, a);
    assert!(service.pump(&c, &activity));
    started_rx.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
    service.request(&c, &lib, Some(PhotoId(2)));
    let b = candidate(&service, &c, PhotoId(2), Source::File)?;
    service.receive(&c, b);
    assert!(service.pump(&c, &activity));
    assert!(started_rx.try_recv().is_err(), "only one inference can run");
    let score_a = read_logits([0.0; 10]).map_err(|e| e.to_string())?;
    release_tx.send(Ok(score_a.clone())).map_err(|e| e.to_string())?;
    until(|| {
        service.pump(&c, &activity);
        started_rx.try_recv().is_ok()
    })?;
    assert!(service.reading(&c, &lib, PhotoId(2)).is_none());
    service.request(&c, &lib, Some(PhotoId(1)));
    assert_eq!(service.reading(&c, &lib, PhotoId(1)), Some(score_a));
    service.request(&c, &lib, Some(PhotoId(2)));
    // Disable while B is in the old model. A same-generation or library swap
    // must not make its result authoritative again.
    service.disable_for_test();
    let score_b = read_logits([1.0; 10]).map_err(|e| e.to_string())?;
    release_tx.send(Ok(score_b)).map_err(|e| e.to_string())?;
    until(|| !service.pump(&c, &activity))?;
    assert!(service.reading(&c, &lib, PhotoId(2)).is_none());
    assert!(service.interest(PhotoId(2), Target::of(&c, PhotoId(2)).ok_or("fixture")?.recipe.key()).is_none());
    assert_eq!(c.photo(PhotoId(1)).ok_or("fixture")?.rating, 0);
    assert_eq!(c.photo(PhotoId(2)).ok_or("fixture")?.flag, lightcraft_catalog::Flag::None);
    Ok(())
}

#[test]
fn canonical_source_change_and_library_change_retire_old_scores() -> Result<(), String> {
    let c = catalog()?;
    let library = Arc::new(());
    let activity = crate::activity::Activity::default();
    let mut service = Service::default();
    service.set_test_model(model()?, Arc::new(|_| read_logits([0.0; 10]).map_err(|e| e.to_string())));
    service.request(&c, &library, Some(PhotoId(1)));
    service.receive(&c, candidate(&service, &c, PhotoId(1), Source::File)?);
    until(|| !service.pump(&c, &activity))?;
    let first = service.reading(&c, &library, PhotoId(1)).ok_or("reading")?;
    assert_eq!(service.display_reading_from_source(&c, &library, PhotoId(1), Source::File), Some((first.mean, Source::File, [1, 1])));
    assert!(service.display_reading_from_source(&c, &library, PhotoId(1), Source::Render).is_none());
    let changed = candidate(&service, &c, PhotoId(1), Source::Render)?;
    service.receive(&c, changed);
    assert!(service.reading(&c, &library, PhotoId(1)).is_none(), "source changes retire the previous key");
    assert!(service.display_reading_from_source(&c, &library, PhotoId(1), Source::Render).is_none());
    until(|| !service.pump(&c, &activity))?;
    let second = service.reading(&c, &library, PhotoId(1)).ok_or("new reading")?;
    assert_eq!(service.display_reading_from_source(&c, &library, PhotoId(1), Source::Render), Some((second.mean, Source::Render, [1, 1])));
    service.request(&c, &library, Some(PhotoId(2)));
    assert!(service.display_reading_from_source(&c, &library, PhotoId(1), Source::Render).is_none());
    service.request(&c, &library, Some(PhotoId(1)));
    assert_eq!(service.display_reading_from_source(&c, &library, PhotoId(1), Source::Render), Some((second.mean, Source::Render, [1, 1])));
    let new_library = Arc::new(());
    service.request(&c, &new_library, Some(PhotoId(1)));
    assert!(service.reading(&c, &new_library, PhotoId(1)).is_none());
    Ok(())
}

#[test]
fn actual_prepared_payloads_are_bounded_and_disabled_has_no_worker() -> Result<(), String> {
    let mut c = catalog()?;
    for id in 3..=12 {
        let name = format!("p{id}.jpg");
        let p = Photo::new(PhotoId(id), Origin::File { path: format!("/authored/{name}") }, &name, "JPEG", 1024, 768, "2026-01-01T00:00:00");
        c.apply(Op::AddPhoto { photo: Box::new(p) }).map_err(|e| e.to_string())?;
    }
    let lib = Arc::new(());
    let mut service = Service::default();
    let activity = Activity::default();
    service.request(&c, &lib, Some(PhotoId(1)));
    assert!(!service.pump(&c, &activity));
    assert!(service.worker.is_none() && service.pending.is_empty());
    service.set_test_model(model()?, Arc::new(|_| read_logits([0.0; 10]).map_err(|e| e.to_string())));
    for id in 1..=12 {
        let id = PhotoId(id);
        service.request(&c, &lib, Some(id));
        let attempt = candidate(&service, &c, id, Source::File)?;
        service.receive(&c, attempt);
        assert_eq!(service.pending.len(), service.work.pending_len());
        assert!(service.pending.len() <= crate::aesthetic_work::MAX_PENDING);
    }
    assert_eq!(service.pending.len(), crate::aesthetic_work::MAX_PENDING);
    let last = candidate(&service, &c, PhotoId(12), Source::File)?;
    service.receive(&c, last);
    assert_eq!(service.pending.len(), crate::aesthetic_work::MAX_PENDING);
    service.disable_for_test();
    assert!(service.worker.is_none());
    assert!(service.pending.is_empty() && service.work.pending_len() == 0);
    Ok(())
}

#[test]
fn edited_recipe_and_reactivation_reject_the_old_actual_result() -> Result<(), String> {
    let mut c = catalog()?;
    let lib = Arc::new(());
    let activity = Activity::default();
    let id = PhotoId(1);
    let (start_tx, start_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release = Mutex::new(release_rx);
    let mut service = Service::default();
    service.set_test_model(
        model()?,
        Arc::new(move |_| {
            start_tx.send(()).map_err(|e| e.to_string())?;
            release.lock().map_err(|e| e.to_string())?.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
            read_logits([0.0; 10]).map_err(|e| e.to_string())
        }),
    );
    service.request(&c, &lib, Some(id));
    let attempt = candidate(&service, &c, id, Source::File)?;
    service.receive(&c, attempt);
    assert!(service.pump(&c, &activity));
    start_rx.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
    let mut d = (*c.photo(id).ok_or("fixture photo")?.develop).clone();
    d.light.exposure += 0.5;
    c.apply(Op::SetDevelop { id, settings: Arc::new(d), label: "authored edit".into(), edited: None }).map_err(|e| e.to_string())?;
    assert!(service.reading(&c, &lib, id).is_none());
    service.set_test_model(model()?, Arc::new(|_| read_logits([0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 8.0]).map_err(|e| e.to_string())));
    service.request(&c, &lib, Some(id));
    let attempt = candidate(&service, &c, id, Source::Render)?;
    service.receive(&c, attempt);
    assert!(service.pump(&c, &activity) && service.work.in_flight(), "retired worker still owns its one slot");
    assert!(service.reading(&c, &lib, id).is_none());
    release_tx.send(()).map_err(|e| e.to_string())?;
    until(|| !service.pump(&c, &activity))?;
    let reading = service.reading(&c, &lib, id).ok_or("new reading")?;
    assert!(reading.mean > 9.0, "only the new generation and recipe may display");
    c.apply(Op::SetDeleted { id, deleted: true }).map_err(|e| e.to_string())?;
    assert!(service.reading(&c, &lib, id).is_none());
    Ok(())
}

#[test]
fn pack_only_provider_deduplicates_and_retires_old_prepared_input() -> Result<(), String> {
    let c = catalog()?;
    let lib = Arc::new(());
    let activity = crate::activity::Activity::default();
    let mut service = Service::default();
    let score = read_logits([0.0; 10]).map_err(|e| e.to_string())?;
    let valid_score = score.clone();
    service.set_test_model(model()?, Arc::new(move |_| Ok(valid_score.clone())));
    service.request(&c, &lib, Some(PhotoId(1)));
    let a = candidate(&service, &c, PhotoId(1), Source::File)?;
    let key_a = a.prepared.as_ref().ok_or("prepared input")?.0;
    let (start, started) = mpsc::channel();
    let (release, released) = mpsc::channel();
    assert!(service.offer_pack(key_a, &activity, move || {
        let _ = start.send(());
        let _ = released.recv_timeout(Duration::from_secs(5));
        a
    }));
    started.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
    let duplicate = candidate(&service, &c, PhotoId(1), Source::File)?;
    assert!(!service.offer_pack(key_a, &activity, move || duplicate));
    service.request(&c, &lib, Some(PhotoId(2)));
    let b = candidate(&service, &c, PhotoId(2), Source::File)?;
    let key_b = b.prepared.as_ref().ok_or("prepared input")?.0;
    assert!(!service.offer_pack(key_b, &activity, move || b), "old prepare must drain first");
    release.send(()).map_err(|e| e.to_string())?;
    until(|| !service.pump(&c, &activity))?;
    assert!(service.reading(&c, &lib, PhotoId(2)).is_none());
    service.request(&c, &lib, Some(PhotoId(1)));
    assert!(service.reading(&c, &lib, PhotoId(1)).is_none(), "retired target's prepare must be discarded");
    service.request(&c, &lib, Some(PhotoId(2)));
    let b = candidate(&service, &c, PhotoId(2), Source::File)?;
    assert!(service.offer_pack(key_b, &activity, move || b));
    until(|| {
        service.pump(&c, &activity);
        service.reading(&c, &lib, PhotoId(2)).is_some()
    })?;
    assert_eq!(service.reading(&c, &lib, PhotoId(2)), Some(score));
    let duplicate = candidate(&service, &c, PhotoId(2), Source::File)?;
    assert!(!service.offer_pack(key_b, &activity, move || duplicate));
    assert_eq!(c.photo(PhotoId(2)).ok_or("fixture")?.rating, 0);
    assert_eq!(c.photo(PhotoId(2)).ok_or("fixture")?.flag, lightcraft_catalog::Flag::None);
    Ok(())
}

#[test]
fn default_aesthetic_enable_without_consent_is_inert() {
    let mut session = crate::Session::new();
    assert_eq!(session.aesthetic_status(), crate::AestheticStatus::Off);
    session.set_aesthetic_enabled(true);
    session.aesthetic_request(Some(PhotoId(1)));
    assert!(!session.aesthetic_pump());
    assert!(session.aesthetic_reading(PhotoId(1)).is_none());
    assert_eq!(session.aesthetic_status(), crate::AestheticStatus::Off);
    session.set_aesthetic_enabled_with_consent(true, false);
    assert_eq!(session.aesthetic_status(), crate::AestheticStatus::Off);
}

#[cfg(all(
    feature = "embedded-aesthetics-v1",
    any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
))]
#[test]
fn consented_embedded_model_loads_only_on_explicit_enable_and_retires() -> Result<(), String> {
    let mut session = crate::Session::new();
    session.set_aesthetic_enabled_with_consent(true, true);
    assert_eq!(session.aesthetic_status(), crate::AestheticStatus::Loading);
    until(|| {
        session.aesthetic_pump();
        session.aesthetic_status() == crate::AestheticStatus::Ready
    })?;
    session.set_aesthetic_enabled(false);
    assert_eq!(session.aesthetic_status(), crate::AestheticStatus::Off);
    assert!(session.aesthetic_reading(PhotoId(1)).is_none());
    Ok(())
}

#[test]
fn review_replaces_prepared_pending_but_keeps_library_work_and_the_running_slot() -> Result<(), String> {
    let mut c = catalog()?;
    for id in 3..=4 {
        let name = format!("p{id}.jpg");
        let p = Photo::new(PhotoId(id), Origin::File { path: format!("/authored/{name}") }, &name, "JPEG", 1024, 768, "2026-01-01T00:00:00");
        c.apply(Op::AddPhoto { photo: Box::new(p) }).map_err(|e| e.to_string())?;
    }
    let lib = Arc::new(());
    let activity = Activity::default();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release = Mutex::new(release_rx);
    let mut service = Service::default();
    service.set_test_model(
        model()?,
        Arc::new(move |_| {
            started_tx.send(()).map_err(|e| e.to_string())?;
            release.lock().map_err(|e| e.to_string())?.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
            read_logits([0.0; 10]).map_err(|e| e.to_string())
        }),
    );
    // First Review receipt already owns the physical worker slot.
    service.request_with_policy(&c, &lib, Some(PhotoId(1)), true);
    service.receive(&c, candidate(&service, &c, PhotoId(1), Source::File)?);
    assert!(service.pump(&c, &activity));
    started_rx.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;

    // A Library request queues as before.
    service.request(&c, &lib, Some(PhotoId(2)));
    service.receive(&c, candidate(&service, &c, PhotoId(2), Source::File)?);
    // A staged Review member is subsequently abandoned.
    service.request_with_policy(&c, &lib, Some(PhotoId(3)), true);
    service.receive(&c, candidate(&service, &c, PhotoId(3), Source::File)?);
    assert_eq!(service.pending.len(), 2);
    let abandoned = *service.review_pending.iter().next().ok_or("review pending")?;
    service.request_with_policy(&c, &lib, Some(PhotoId(4)), true);
    assert!(!service.pending.contains_key(&abandoned));
    assert!(!service.work.contains(service.scope.as_ref().ok_or("scope")?, abandoned));
    service.receive(&c, candidate(&service, &c, PhotoId(4), Source::File)?);
    assert_eq!(service.pending.len(), service.work.pending_len());
    assert_eq!(service.pending.len(), 2);
    assert!(service.work.in_flight());
    assert!(started_rx.try_recv().is_err());
    assert!(service.reading(&c, &lib, PhotoId(4)).is_none());

    // Current Review wins; exact Library work remains ordinary cache-only.
    release_tx.send(()).map_err(|e| e.to_string())?;
    until(|| {
        service.pump(&c, &activity);
        started_rx.try_recv().is_ok()
    })?;
    assert_eq!(service.worker.as_ref().and_then(|w| w.flight.as_ref()).map(|r| r.cache_key().render().recipe().member()), Some(PhotoId(4)));
    release_tx.send(()).map_err(|e| e.to_string())?;
    until(|| {
        service.pump(&c, &activity);
        started_rx.try_recv().is_ok()
    })?;
    assert_eq!(service.worker.as_ref().and_then(|w| w.flight.as_ref()).map(|r| r.cache_key().render().recipe().member()), Some(PhotoId(2)));
    assert!(service.reading(&c, &lib, PhotoId(4)).is_some());
    release_tx.send(()).map_err(|e| e.to_string())?;
    until(|| !service.pump(&c, &activity))?;
    assert!(service.cached.peek(&abandoned).is_none());
    service.request(&c, &lib, Some(PhotoId(2)));
    assert!(service.reading(&c, &lib, PhotoId(2)).is_some());
    service.request(&c, &lib, Some(PhotoId(1)));
    assert!(service.reading(&c, &lib, PhotoId(1)).is_some(), "completed exact formerly running receipt may cache");
    assert!(service.review_pending.is_empty());
    Ok(())
}

#[test]
fn review_exit_drops_unstarted_review_work_and_same_target_library_adopts_it() -> Result<(), String> {
    let c = catalog()?;
    let lib = Arc::new(());
    let activity = Activity::default();
    let mut service = Service::default();
    service.set_test_model(model()?, Arc::new(|_| read_logits([0.0; 10]).map_err(|e| e.to_string())));
    service.request_with_policy(&c, &lib, Some(PhotoId(1)), true);
    service.receive(&c, candidate(&service, &c, PhotoId(1), Source::File)?);
    assert_eq!(service.review_pending.len(), 1);
    service.request(&c, &lib, None); // Review exit without a Library target
    assert!(service.review_pending.is_empty());
    assert!(service.pending.is_empty() && service.work.pending_len() == 0);
    assert!(!service.pump(&c, &activity));
    assert!(service.worker.is_none());

    service.request_with_policy(&c, &lib, Some(PhotoId(1)), true);
    service.receive(&c, candidate(&service, &c, PhotoId(1), Source::File)?);
    service.request(&c, &lib, Some(PhotoId(1))); // promotes existing exact payload
    assert!(service.review_pending.is_empty());
    assert_eq!(service.pending.len(), 1);
    service.request_with_policy(&c, &lib, Some(PhotoId(2)), true);
    let late = candidate(&service, &c, PhotoId(2), Source::File)?;
    service.request_with_policy(&c, &lib, None, true);
    service.receive(&c, late);
    assert_eq!(service.pending.len(), 1, "late Review preparation is rejected, adopted Library work survives");
    until(|| !service.pump(&c, &activity))?;
    service.request(&c, &lib, Some(PhotoId(1)));
    assert!(service.reading(&c, &lib, PhotoId(1)).is_some());
    assert!(service.worker.is_some());
    Ok(())
}
