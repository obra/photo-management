use super::*;

const A: &[u8] = &[0; 8];
const B: &[u8] = &[0; 4];

fn admission() -> Result<u64, Refusal> {
    // Deliberate model-free admission fixture; no claim machine/RSS sampled.
    memory_admission(Some(16 << 30), Some(8 << 30), 1 << 30, true)
}

#[test]
#[ignore = "explicit Linux O_TMPFILE plus procfs capability probe; authored private files only"]
fn acquisition_mints_no_named_install_and_rejects_failed_transfer() {
    let dir = FixtureDir::new().unwrap();
    let cancel = AtomicBool::new(false);
    assert!(matches!(FixtureInstall::acquire(&dir, false, &cancel, A, B), Err(InstallRefusal::Consent)));
    assert!(matches!(FixtureInstall::acquire(&dir, true, &cancel, &A[..7], B), Err(InstallRefusal::Size)));
    assert!(matches!(FixtureInstall::acquire(&dir, true, &cancel, A, &[0; 5]), Err(InstallRefusal::Size)));
    assert!(dir.is_empty());
    struct CancellingReader<'a>(&'a AtomicBool);
    impl Read for CancellingReader<'_> {
        fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
            bytes[0] = 0;
            self.0.store(true, Ordering::Release);
            Ok(1)
        }
    }
    let root = dir.open().unwrap();
    assert!(matches!(stream_fixture_asset(&root, 8, CancellingReader(&cancel), &cancel), Err(InstallRefusal::Cancelled)));
    assert!(dir.is_empty());
    // A new acquisition owns a fresh cancellation flag. Never rearm a
    // cancelled request by resetting its monotonic retirement signal.
    let cancel = AtomicBool::new(false);
    let install = FixtureInstall::acquire(&dir, true, &cancel, A, B).expect("O_TMPFILE and own descriptor reopen capability");
    assert!(dir.is_empty(), "the live files have no install pathname");
    for asset in [&install.weights_fixture, &install.tokenizer_fixture] {
        let metadata = asset.0.metadata().unwrap();
        let flags = fs::fcntl_getfl(&asset.0).unwrap();
        assert_eq!(metadata.nlink(), 0);
        assert_eq!(metadata.mode() & 0o7777, 0o400);
        assert!(!flags.contains(OFlags::PATH));
        assert_eq!(flags & OFlags::ACCMODE, OFlags::RDONLY);
    }
    cancel.store(true, Ordering::Release);
    assert!(matches!(FixtureInstall::acquire(&dir, true, &cancel, A, B), Err(InstallRefusal::Cancelled)));
    drop(install);
    assert!(dir.is_empty());
}

#[test]
#[ignore = "explicit Linux O_TMPFILE plus real worker lifecycle; no model or original data"]
fn cancellation_keeps_worker_slot_until_actual_join_and_refuses_same_ids_aba() {
    use std::sync::mpsc;
    let dir = FixtureDir::new().unwrap();
    let cancel = AtomicBool::new(false);
    let install = FixtureInstall::acquire(&dir, true, &cancel, A, B).expect("anonymous capability");
    let id = install.identity.clone();
    let mut owner = Owner::new(install);
    let now = Instant::now();
    let request = SelectionRequest::begin([PhotoId(1), PhotoId(2)], now).unwrap();
    let equal_ids_new_owner = SelectionRequest::begin(request.members, now).unwrap();
    assert!(matches!(owner.start(&request, false, admission(), |_| panic!("no consent")), Err(InstallRefusal::Consent)));
    assert!(matches!(owner.start(&request, true, Err(Refusal::Memory), |_| panic!("no memory")), Err(InstallRefusal::Memory)));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    owner
        .start(&request, true, admission(), move |input| {
            assert!(Arc::ptr_eq(&id, &input.installed));
            assert_eq!(input.weights.metadata().unwrap().nlink(), 0);
            assert_eq!(input.tokenizer.metadata().unwrap().nlink(), 0);
            entered_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(!input.request.live(Instant::now()), "worker observes the retired owner");
            Ok(())
        })
        .unwrap();
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    owner.cancel();
    assert!(matches!(owner.start(&equal_ids_new_owner, true, admission(), |_| panic!("old worker live")), Err(InstallRefusal::Busy)));
    assert!(matches!(owner.finish(&equal_ids_new_owner), Err(InstallRefusal::Busy)));
    owner.withdraw();
    release_tx.send(()).unwrap();
    let wait = Instant::now();
    loop {
        match owner.finish(&equal_ids_new_owner) {
            Err(InstallRefusal::Busy) if wait.elapsed() < Duration::from_secs(2) => thread::yield_now(),
            Err(InstallRefusal::Stale) => break,
            other => panic!("unexpected worker completion: {other:?}"),
        }
    }
    assert!(matches!(owner.start(&equal_ids_new_owner, true, admission(), |_| panic!("install closed")), Err(InstallRefusal::Stale)));
    assert!(dir.is_empty());
}

#[test]
fn request_deadline_and_equal_ids_are_not_reusable_authority() {
    let now = Instant::now();
    let a = SelectionRequest::begin([PhotoId(1), PhotoId(2)], now).unwrap();
    // Pure lifecycle test: identical selected members are not an identity.
    assert!(matches!(SelectionRequest::begin([PhotoId(1), PhotoId(1)], now), Err(InstallRefusal::Scope)));
    assert!(a.live(now));
    assert!(!a.live(now + SELECTION_AGE));
    let b = SelectionRequest::begin(a.members, now).unwrap();
    assert!(!Arc::ptr_eq(&a.identity, &b.identity));
    a.retire();
    assert!(!a.live(now));
    assert!(b.live(now));
}

#[test]
#[ignore = "explicit Linux anonymous handles and exact joined publication; synthetic scalar only"]
fn single_completion_uses_current_install_and_exact_selection() {
    use std::io::{Seek, SeekFrom};
    let dir = FixtureDir::new().unwrap();
    let cancel = AtomicBool::new(false);
    let install = FixtureInstall::acquire(&dir, true, &cancel, A, B).expect("anonymous capability");
    let mut owner = Owner::new(install);

    fn work(mut input: WorkerInput) -> Result<(), InstallRefusal> {
        // Both actual anonymous read-only handles remain usable even though
        // no filename is available. Count fixture reads, not compare model
        // bytes or assert unchanged source content.
        input.weights.seek(SeekFrom::Start(0)).map_err(|_| InstallRefusal::Worker)?;
        input.tokenizer.seek(SeekFrom::Start(0)).map_err(|_| InstallRefusal::Worker)?;
        let a = std::io::copy(&mut input.weights, &mut std::io::sink()).map_err(|_| InstallRefusal::Worker)?;
        let b = std::io::copy(&mut input.tokenizer, &mut std::io::sink()).map_err(|_| InstallRefusal::Worker)?;
        if (a, b) != (8, 4) {
            return Err(InstallRefusal::Worker);
        }
        Ok(())
    }
    fn finish(owner: &mut Owner, selection: &SelectionRequest) -> Result<(), InstallRefusal> {
        let start = Instant::now();
        loop {
            match owner.finish(selection) {
                Err(InstallRefusal::Busy) if start.elapsed() < Duration::from_secs(2) => thread::yield_now(),
                result => return result,
            }
        }
    }

    let selection = SelectionRequest::begin([PhotoId(1), PhotoId(2)], Instant::now()).unwrap();
    let equal_ids_new_owner = SelectionRequest::begin(selection.members, Instant::now()).unwrap();
    owner.start(&selection, true, admission(), work).unwrap();
    // Same selected IDs with a different owner identity are not authority,
    // even if no explicit cancel was fired in this synthetic fixture.
    assert_eq!(finish(&mut owner, &equal_ids_new_owner), Err(InstallRefusal::Stale));
    assert!(owner.flight.is_none());
    assert!(!selection.live(Instant::now()));
    owner.start(&equal_ids_new_owner, true, admission(), work).unwrap();
    assert_eq!(finish(&mut owner, &equal_ids_new_owner), Ok(()));
    assert!(owner.flight.is_none());
    assert!(!equal_ids_new_owner.live(Instant::now()));
    assert!(matches!(owner.start(&equal_ids_new_owner, true, admission(), |_| panic!("consumed selection")), Err(InstallRefusal::Stale)));
    owner.withdraw();
    assert!(dir.is_empty());
}

#[cfg(feature = "local-semantic-anonymous-install-qualification")]
#[test]
#[ignore = "explicit anonymous test fixture acquisition and existing joined worker; no actual model"]
fn acquired_fixture_worker_reaches_typed_anonymous_math_intake_without_model_approval() {
    use lightcraft_semantic::{
        AnonymousQualificationTokenizer, AnonymousQualificationWeights, DESCRIPTOR, Error, QualificationTokenizer, QualificationTower, Tower,
    };

    let dir = FixtureDir::new().unwrap();
    let cancel = AtomicBool::new(false);
    // Deliberately malformed ten-byte Safetensors fixture, long enough to
    // enter the actual parser. Acquire this pair atomically under its own
    // freshly minted identity rather than retaining the earlier toy receipt.
    let install = FixtureInstall::acquire_malformed_math(&dir, true, &cancel).unwrap();
    let identity = install.identity.clone();
    let mut owner = Owner::new(install);
    let selection = SelectionRequest::begin([PhotoId(1), PhotoId(2)], Instant::now()).unwrap();
    owner
        .start(&selection, true, admission(), move |input| {
            assert!(Arc::ptr_eq(&input.installed, &identity));
            assert_eq!(input.weights.metadata().unwrap().len(), 10);
            assert_eq!(input.tokenizer.metadata().unwrap().len(), 4);
            let weights =
                AnonymousQualificationWeights::from_opened_fixture(input.weights, DESCRIPTOR.revision).map_err(|_| InstallRefusal::Worker)?;
            assert!(matches!(QualificationTower::load_from_anonymous_fixture(weights, Tower::Image, 2 << 30), Err(Error::Model("header length"))));
            let tokenizer =
                AnonymousQualificationTokenizer::from_opened_fixture(input.tokenizer, DESCRIPTOR.revision).map_err(|_| InstallRefusal::Worker)?;
            assert!(QualificationTokenizer::from_anonymous_fixture(tokenizer).is_err());
            assert!(!lightcraft_semantic::production_available());
            Ok(())
        })
        .unwrap();
    let start = Instant::now();
    loop {
        match owner.finish(&selection) {
            Err(InstallRefusal::Busy) if start.elapsed() < Duration::from_secs(2) => thread::yield_now(),
            result => {
                assert_eq!(result, Ok(()));
                break;
            }
        }
    }
    assert!(!selection.live(Instant::now()));
    assert!(owner.flight.is_none());
    owner.withdraw();
    assert!(dir.is_empty());
}
