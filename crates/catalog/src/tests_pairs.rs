//! Which files are one photo, told from the photos one by one as docs/design.md says it, beside what the columns keep.

use std::collections::BTreeMap;

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use super::*;
use crate::columns::tag;

/// What `t` says of a time, part by part from the year to the second.
pub(crate) fn time_parts(t: Option<&str>) -> Vec<u32> {
    let t = t.unwrap_or_default().trim();
    let places = [(0, 4, 0..=9999), (5, 7, 1..=12), (8, 10, 1..=31), (11, 13, 0..=23), (14, 16, 0..=59), (17, 19, 0..=59)];
    let digits = |(from, to, range): (usize, usize, std::ops::RangeInclusive<u32>)| {
        t.get(from..to).filter(|s| s.bytes().all(|b| b.is_ascii_digit())).and_then(|s| s.parse().ok()).filter(|v| range.contains(v))
    };
    let mut parts: Vec<_> = places.into_iter().map_while(digits).collect();
    // A bare year zero is not usable evidence of the capture time.
    if parts.as_slice() == [0] {
        parts.clear();
    }
    parts
}

fn agree(raw: &Photo, other: &Photo) -> bool {
    let parts = |p: &Photo| if p.capture_provenance.clock_untrusted() { Vec::new() } else { time_parts(p.captured.as_deref()) };
    let (a, b) = (parts(raw), parts(other));
    let fractional = |p: &Photo, parts: &[u32]| {
        if p.capture_provenance != CaptureProvenance::RecordedMetadata {
            return None;
        }
        let iso = p.captured.as_deref()?;
        if parts.len() != 6
            || iso.as_bytes().get(10) != Some(&b'T')
            || !crate::dates::ends_as_a_time_does(iso)
            || lightcraft_meta::DateTime::parse_iso(iso).is_none()
        {
            return None;
        }
        let digits: String = iso.get(19..)?.strip_prefix('.')?.chars().take_while(char::is_ascii_digit).take(7).collect();
        let n = digits.len();
        let value = digits.parse::<u32>().ok()?;
        Some(value * 10u32.pow(7 - n as u32))
    };
    let fractions_agree = match (fractional(raw, &a), fractional(other, &b)) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    };
    let times = fractions_agree && a.iter().zip(&b).all(|(a, b)| a == b);
    let serial = |p: &Photo| Some(p.meta.serial_number.trim().to_lowercase()).filter(|s| s.chars().any(|c| c != '0'));
    let camera = |p: &Photo| p.meta.camera.trim().to_lowercase();
    let cameras = match (serial(raw), serial(other)) {
        (Some(a), Some(b)) => a == b,
        _ => camera(raw).is_empty() || camera(other).is_empty() || camera(raw) == camera(other),
    };
    let shape = |p: &Photo| f64::from(p.width.max(p.height)) / f64::from(p.width.min(p.height));
    let shapes = [raw, other].iter().any(|p| p.width.min(p.height) == 0) || (shape(raw) - shape(other)).abs() < 0.035;
    times && cameras && shapes
}

/// Each companion with its raw, found by comparing every photo with every other.
fn slowly(c: &Catalog) -> BTreeMap<PhotoId, PhotoId> {
    let tags = |p: &Photo| c.columns().tags_at(c.columns().row_of(p.id).unwrap());
    let key = |p: &Photo| {
        let Source::File { path } = &p.source else { return None };
        let (stem, _) = p.file_name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty())?;
        let dir = &path[..=path.rfind(['/', '\\'])?];
        // (a path or a name that isn't what it looks like is left alone)
        (p.copy_of.is_none() && tags(p) & (tag::ODD_PATH | tag::ODD_TEXT) == 0)
            .then(|| (crate::query::folder_key(dir), stem.to_lowercase(), p.local, p.deleted))
    };
    let mut names: BTreeMap<_, Vec<&Photo>> = BTreeMap::new();
    for p in c.photos() {
        if let Some(key) = key(p) {
            names.entry(key).or_default().push(p);
        }
    }
    let mut found = BTreeMap::new();
    for files in names.values() {
        let raws: Vec<_> = files.iter().filter(|p| p.kind == MediaKind::Raw).collect();
        let [raw] = raws[..] else { continue };
        let picture = |p: &Photo| p.kind == MediaKind::Image && ["JPEG", "JPG", "HEIC", "HEIF", "HIF"].contains(&&*p.format.to_uppercase());
        found.extend(files.iter().filter(|p| picture(p) && agree(raw, p)).map(|p| (p.id, raw.id)));
    }
    found
}

/// The pairs kept are the ones found slowly, asked from either side.
pub(crate) fn pairs_agree(c: &Catalog) -> std::result::Result<(), TestCaseError> {
    let pairs = slowly(c);
    for p in c.photos() {
        prop_assert_eq!(c.companion_of(p.id), pairs.get(&p.id).copied(), "the raw of photo {}", p.id.0);
        let with: Vec<PhotoId> = pairs.iter().filter(|(_, raw)| **raw == p.id).map(|(id, _)| *id).collect();
        let mut companions = c.companions(p.id).to_vec();
        companions.sort_unstable();
        prop_assert_eq!(companions, with, "what goes with photo {}", p.id.0);
    }
    let differ = |(jpeg, raw): (&PhotoId, &PhotoId)| {
        let decided = |id: &PhotoId| c.photo(*id).map(|p| (p.flag, p.rating, p.label));
        (decided(jpeg) != decided(raw)).then_some((*raw, *jpeg))
    };
    let mut asked: Vec<_> = pairs.iter().filter_map(differ).collect();
    asked.sort_unstable();
    prop_assert_eq!(c.pairs_that_differ(), asked);
    Ok(())
}

fn file(id: u64, name: &str) -> Photo {
    let raw = name.to_lowercase().ends_with(".nef");
    let mut p = Photo::new(
        PhotoId(id),
        Source::File { path: format!("/pics/{name}") },
        name.rsplit('/').next().unwrap(),
        if raw { "NEF" } else { "JPEG" },
        6000,
        4000,
        "2026-01-01T00:00:00",
    );
    p.kind = if raw { MediaKind::Raw } else { MediaKind::Image };
    p.captured = Some("2016-05-14T10:00:00".into());
    p
}

fn library(photos: Vec<Photo>) -> Catalog {
    let mut c = Catalog::new();
    c.apply(Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } }).unwrap();
    c.apply(Op::Batch { ops: photos.into_iter().map(|p| Op::AddPhoto { photo: Box::new(p) }).collect() }).unwrap();
    c
}

fn shown(c: &Catalog, text: &str) -> Vec<u64> {
    let mut ids: Vec<u64> = c.query(&Filter { text: text.into(), ..Default::default() }, &Sort::default()).iter().map(|id| id.0).collect();
    ids.sort_unstable();
    ids
}

/// The JPEG beside a raw is not another photo, and what a search asks of a file it finds on either.
#[test]
fn a_raw_and_its_jpeg_are_one_photo() {
    let mut c = library(vec![file(1, "DSC_1.NEF"), file(2, "dsc_1.jpg"), file(3, "DSC_2.NEF"), file(4, "DSC_3.JPG")]);
    assert_eq!((c.companion_of(PhotoId(2)), c.companions(PhotoId(1))), (Some(PhotoId(1)), &[PhotoId(2)][..]));
    assert_eq!((shown(&c, ""), c.library_counts().total), (vec![1, 3, 4], 3));
    assert_eq!(shown(&c, "has:jpeg"), [1, 4]);
    assert_eq!(shown(&c, "has:raw has:jpeg"), [1]);
    assert_eq!(shown(&c, "dsc_1.jpg"), [1]);
    assert_eq!(shown(&c, "ext:jpg"), [1, 4]);

    // an album that has only the JPEG shows the raw, in the place the JPEG had
    let ids = |ids: &[u64]| ids.iter().copied().map(PhotoId).collect::<Vec<_>>();
    c.apply(Op::AddAlbum { album: Album { photos: ids(&[3, 4, 2]), ..Album::new(AlbumId(1), "A") } }).unwrap();
    c.apply(Op::SetAlbumPhotoOrder { id: AlbumId(1), order: ids(&[4, 2, 3]) }).unwrap();
    let by_hand = Sort { key: SortKey::Custom, ascending: true, ..Default::default() };
    let album = Filter { album: Some(AlbumId(1)), ..Default::default() };
    assert_eq!((c.query(&album, &by_hand), c.album_count(AlbumId(1))), (ids(&[4, 1, 3]), 3));

    // Turning off linked gestures does not split the exposure in any browser or search.
    c.apply(Op::SetLibrarySettings { settings: LibrarySettings { pairs: false, ..Default::default() } }).unwrap();
    assert!(!c.settings().pairs);
    assert_eq!((shown(&c, ""), c.companion_of(PhotoId(2))), (vec![1, 3, 4], Some(PhotoId(1))));
    assert_eq!(shown(&c, "dsc_1.jpg"), [1]);
    assert_eq!((c.query(&album, &by_hand), c.album_count(AlbumId(1))), (ids(&[4, 1, 3]), 3));
}

/// A file is never hidden that could be a photo of its own.
#[test]
fn what_is_not_of_one_press_is_not_a_pair() {
    let with = |change: &dyn Fn(&mut Photo)| {
        let mut other = file(2, "DSC_1.JPG");
        change(&mut other);
        shown(&library(vec![file(1, "DSC_1.NEF"), other]), "").len()
    };
    assert_eq!(with(&|_| {}), 1);
    assert_eq!(with(&|p| p.captured = None), 1, "nothing says otherwise");
    assert_eq!(with(&|p| (p.width, p.height) = (1620, 1080)), 1, "a smaller one");
    assert_eq!(with(&|p| p.captured = Some("2016-05-14T10:00:07".into())), 2, "of another time");
    assert_eq!(with(&|p| (p.width, p.height) = (4000, 4000)), 2, "cropped");
    assert_eq!(with(&|p| p.format = "TIFF".into()), 2, "an export");
    assert_eq!(with(&|p| p.format = "HEIF".into()), 1, "a camera HEIF companion");
    assert_eq!(with(&|p| p.source = Source::File { path: "/other/DSC_1.JPG".into() }), 2, "in another folder");
    assert_eq!(shown(&library(vec![file(1, "DSC_1.NEF"), file(2, "DSC_1.JPG"), file(3, "dsc_1.nef")]), "").len(), 3, "two raws of one name");
}

/// Distinct precise recorded instants within one second must not hide either original.
#[test]
fn precise_subseconds_disagree_only_when_both_are_known() {
    let captured = |fraction: &str| Some(format!("2016-05-14T10:00:00{fraction}"));
    for (a, b, paired) in [
        (".123", ".956", false),
        (".000", ".956", false),
        (".123", ".123", true),
        (".123", ".123000", true),
        (".123+01:00", ".956+01:00", false),
        (".123", "", true),
        ("", ".956", true),
        (".123", ".invalid", true),
    ] {
        let mut raw = file(1, "same.nef");
        let mut jpeg = file(2, "same.jpg");
        raw.captured = captured(a);
        jpeg.captured = captured(b);
        raw.capture_provenance = CaptureProvenance::RecordedMetadata;
        jpeg.capture_provenance = CaptureProvenance::RecordedMetadata;
        raw.flag = Flag::Reject;
        raw.rating = 4;
        jpeg.flag = Flag::Pick;
        jpeg.rating = 3;
        let c = library(vec![raw, jpeg]);
        assert_eq!(c.companion_of(PhotoId(2)), paired.then_some(PhotoId(1)), "{a} vs {b}");
        assert_eq!(shown(&c, "").len(), if paired { 1 } else { 2 });
        assert_eq!(c.photo(PhotoId(1)).map(|p| (p.flag, p.rating)), Some((Flag::Reject, 4)));
        assert_eq!(c.photo(PhotoId(2)).map(|p| (p.flag, p.rating)), Some((Flag::Pick, 3)));
        pairs_agree(&c).unwrap();
    }
}

#[test]
fn malformed_recorded_calendar_and_zone_do_not_supply_precise_subseconds() {
    for (a, b) in [
        ("2016-02-30T10:00:00.123", "2016-02-30T10:00:00.956"),
        ("2016-05-14T10:00:00.123+99:99", "2016-05-14T10:00:00.956+99:99"),
        ("2016-05-14T10:00:00.123+01:60", "2016-05-14T10:00:00.956+01:60"),
    ] {
        let mut raw = file(1, "same.nef");
        let mut jpeg = file(2, "same.jpg");
        raw.captured = Some(a.into());
        jpeg.captured = Some(b.into());
        raw.capture_provenance = CaptureProvenance::RecordedMetadata;
        jpeg.capture_provenance = CaptureProvenance::RecordedMetadata;
        let c = library(vec![raw, jpeg]);
        assert_eq!(c.companion_of(PhotoId(2)), Some(PhotoId(1)), "{a} vs {b}: prior same-second behavior");
        pairs_agree(&c).unwrap();
    }
}

#[test]
fn unknown_declared_and_filesystem_subseconds_do_not_create_new_pair_evidence() {
    for provenance in [CaptureProvenance::Unknown, CaptureProvenance::UserDeclared, CaptureProvenance::FileModified] {
        for raw_has_recorded_time in [true, false] {
            let mut raw = file(1, "same.nef");
            raw.captured = Some("2016-05-14T10:00:00.123".into());
            let mut jpeg = file(2, "same.jpg");
            jpeg.captured = Some("2016-05-14T10:00:00.956".into());
            raw.capture_provenance = if raw_has_recorded_time { CaptureProvenance::RecordedMetadata } else { provenance };
            jpeg.capture_provenance = if raw_has_recorded_time { provenance } else { CaptureProvenance::RecordedMetadata };
            let c = library(vec![raw, jpeg]);
            assert_eq!(c.companion_of(PhotoId(2)), Some(PhotoId(1)), "{provenance:?}, raw recorded: {raw_has_recorded_time}");
            pairs_agree(&c).unwrap();
        }
    }
}

#[test]
fn late_precise_conflict_unpairs_without_changing_physical_marks() {
    let mut raw = file(1, "same.nef");
    raw.captured = Some("2016-05-14T10:00:00.123".into());
    raw.capture_provenance = CaptureProvenance::RecordedMetadata;
    raw.flag = Flag::Reject;
    let mut jpeg = file(2, "same.jpg");
    jpeg.captured = Some("2016-05-14T10:00:00".into());
    jpeg.capture_provenance = CaptureProvenance::RecordedMetadata;
    jpeg.flag = Flag::Pick;
    let mut c = library(vec![raw]);
    c.apply(Op::AddPhoto { photo: Box::new(jpeg) }).unwrap();
    assert_eq!(c.companion_of(PhotoId(2)), Some(PhotoId(1)));
    let undo = c.apply(Op::capture_with_provenance(PhotoId(2), Some("2016-05-14T10:00:00.956".into()), CaptureProvenance::RecordedMetadata)).unwrap();
    assert_eq!(c.companion_of(PhotoId(2)), None);
    assert_eq!(shown(&c, ""), [1, 2]);
    assert_eq!(Catalog::from_snapshot(&c.to_snapshot()).unwrap().companion_of(PhotoId(2)), None);
    assert_eq!(c.photo(PhotoId(1)).map(|p| p.flag), Some(Flag::Reject));
    assert_eq!(c.photo(PhotoId(2)).map(|p| p.flag), Some(Flag::Pick));
    let provenance_undo = c
        .apply(Op::SetCaptureProvenance { id: PhotoId(2), captured: Some("2016-05-14T10:00:00.956".into()), provenance: CaptureProvenance::Unknown })
        .unwrap();
    assert_eq!(c.companion_of(PhotoId(2)), Some(PhotoId(1)));
    c.apply(provenance_undo).unwrap();
    assert_eq!(c.companion_of(PhotoId(2)), None);
    c.apply(undo).unwrap();
    assert_eq!(c.companion_of(PhotoId(2)), Some(PhotoId(1)));
    pairs_agree(&c).unwrap();
}

/// A list on the screen follows a photo that becomes a companion of another, and one that is none any more.
#[test]
fn a_list_follows_the_pairs() {
    let mut c = library((1..40).map(|n| file(n, &format!("DSC_{n}.NEF"))).collect());
    let mut list = Listing::of(&c, Filter::default(), Sort::default(), false);
    c.apply(Op::AddPhoto { photo: Box::new(file(40, "DSC_7.JPG")) }).unwrap();
    list.refresh(&c, None);
    assert_eq!(list.photos().len(), 39);
    c.apply(Op::SetFile { id: PhotoId(7), source: Source::File { path: "/pics/new.NEF".into() }, file_name: "new.NEF".into() }).unwrap();
    assert!(matches!(list.refresh(&c, None), Refreshed::Patched(_)));
    assert_eq!(**list.photos(), c.query(&Filter::default(), &Sort::default()));
    assert_eq!(list.photos().len(), 40);
}

/// The old omitted gesture policy must not prevent visual exposure grouping.
#[test]
fn unconfigured_catalog_always_groups_exposures() {
    let mut c = Catalog::new();
    c.apply(Op::Batch { ops: vec![Op::AddPhoto { photo: Box::new(file(1, "DSC_1.NEF")) }, Op::AddPhoto { photo: Box::new(file(2, "DSC_1.JPG")) }] })
        .unwrap();
    assert!(!c.settings().pairs, "unconfigured catalogs preserve the old action scope");
    assert_eq!(shown(&c, ""), vec![1]);
    assert_eq!(c.companion_of(PhotoId(2)), Some(PhotoId(1)));
    assert_eq!(c.photos().count(), 2, "both physical originals remain");
}

/// The independent oracle treats a missing year just like a missing capture time.
#[test]
fn a_year_zero_alone_does_not_rule_out_a_pair() {
    let mut raw = file(1, "DSC_1.NEF");
    raw.captured = Some("0000".into());
    let c = library(vec![raw, file(2, "DSC_1.JPG")]);
    pairs_agree(&c).unwrap();
    assert_eq!(c.companion_of(PhotoId(2)), Some(PhotoId(1)));
}

/// A brand-new journal defaults to grouped exposures, but the old omitted settings
/// in an already existing catalog must still deserialize as off.
#[test]
fn only_new_journals_start_with_pairs_enabled() {
    let store = MemStore::new();
    let (journal, fresh, report) = Journal::open(Box::new(store.clone())).unwrap();
    assert!(report.created && fresh.settings().pairs);
    drop(journal);
    let (_, reopened, report) = Journal::open(Box::new(store)).unwrap();
    assert!(!report.created && reopened.settings().pairs);

    let mut legacy = MemStore::new();
    let ordinary = Catalog::new();
    let snapshot =
        format!(r#"{{"format":"{}","version":{},"seq":0,"catalog":{}}}"#, crate::journal::FORMAT, crate::journal::VERSION, ordinary.to_snapshot());
    Store::write_atomic(&mut legacy, "catalog.snap", snapshot.as_bytes()).unwrap();
    let (_, reopened, report) = Journal::open(Box::new(legacy)).unwrap();
    assert!(!report.created && !reopened.settings().pairs, "legacy omission is not permission to widen gestures");
}

/// A transferred pair is an exact reciprocal publication, with independent physical marks.
fn verified_transfer_pair() -> [Photo; 2] {
    let mut raw = file(1, "TRANSFER.NEF");
    let mut jpeg = file(2, "TRANSFER.JPG");
    for p in [&mut raw, &mut jpeg] {
        p.capture_provenance = CaptureProvenance::RecordedMetadata;
        p.meta.camera = "Fixture camera".into();
    }
    raw.rating = 5;
    raw.flag = Flag::Pick;
    jpeg.rating = 2;
    jpeg.flag = Flag::Reject;
    raw.transfer_exposure = Some(Box::new(TransferExposure { path: "/pics/TRANSFER.NEF".into(), peer: Some(jpeg.id) }));
    jpeg.transfer_exposure = Some(Box::new(TransferExposure { path: "/pics/TRANSFER.JPG".into(), peer: Some(raw.id) }));
    [raw, jpeg]
}

#[test]
fn transfer_relink_authority_is_not_rewound_by_catalog_undo_or_cold_replay() {
    let store = MemStore::new();
    let (mut journal, mut c, _) = Journal::open(Box::new(store.clone())).unwrap();
    let [raw, jpeg] = verified_transfer_pair();
    let (a, b) = (raw.id, jpeg.id);
    let add = Op::Batch { ops: vec![Op::AddPhoto { photo: Box::new(raw) }, Op::AddPhoto { photo: Box::new(jpeg) }] };
    c.apply(add.clone()).unwrap();
    journal.append(&[add]).unwrap();
    assert_eq!(c.companion_of(b), Some(a));

    // A failed outer transaction must leave the authority and the pair untouched.
    let relink =
        Op::Relink { id: b, file_name: "TRANSFER.JPG".into(), source: Source::File { path: "/pics/TRANSFER.JPG".into() }, format: None, kind: None };
    assert!(c.apply(Op::Batch { ops: vec![relink.clone(), Op::SetRating { id: PhotoId(999), rating: 3 }] }).is_err());
    assert_eq!(c.companion_of(b), Some(a));

    // An explicit relink to the same pathname cannot prove the original owner is there.
    let inverse = c.apply(relink.clone()).unwrap();
    journal.append(&[relink]).unwrap();
    assert!(c.companion_of(b).is_none());
    c.apply(inverse.clone()).unwrap();
    journal.append(&[inverse]).unwrap();
    assert!(c.companion_of(b).is_none());
    drop(journal);

    let (mut journal, c, _) = Journal::open(Box::new(store.clone())).unwrap();
    let assert_separate = |c: &Catalog| {
        assert!(c.companion_of(b).is_none());
        assert_eq!(shown(c, ""), vec![1, 2]);
        let a = c.photo(a).unwrap();
        let b = c.photo(b).unwrap();
        assert_eq!((a.flag, a.rating, b.flag, b.rating), (Flag::Pick, 5, Flag::Reject, 2));
        for p in [a, b] {
            assert!(p.transfer_exposure.as_ref().is_some_and(|proof| proof.peer.is_none()));
        }
    };
    assert_separate(&c);
    journal.snapshot(&c).unwrap();
    drop(journal);
    let (_, c, _) = Journal::open(Box::new(store)).unwrap();
    assert_separate(&c);
}

#[test]
fn selected_transfer_dangling_peer_cannot_rejoin_on_numeric_id_reuse() {
    let [raw, jpeg] = verified_transfer_pair();
    let (a, b) = (raw.id, jpeg.id);
    let mut c = library(vec![raw, jpeg]);
    assert_eq!(c.companion_of(b), Some(a));
    let inverse = c.apply(Op::RemovePhoto { id: b }).unwrap();
    assert_eq!(c.retire_invalid_transfer_pairs(true), 1);
    c.apply(inverse).unwrap();
    assert_eq!(c.companion_of(b), None);
    assert_eq!(shown(&c, ""), vec![1, 2]);
    assert_eq!(c.retire_invalid_transfer_pairs(true), 1);
}

#[test]
fn unproven_or_metadata_free_transfers_never_pair_but_legacy_add_does() {
    let [raw, mut jpeg] = verified_transfer_pair();
    jpeg.capture_provenance = CaptureProvenance::Unknown;
    let mut c = library(vec![raw, jpeg]);
    assert_eq!(c.companion_of(PhotoId(2)), None);
    // An ordinary in-place arrival cannot borrow either transfer's destination name.
    c.apply(Op::AddPhoto { photo: Box::new(file(3, "TRANSFER.HEIF")) }).unwrap();
    assert_eq!(c.companion_of(PhotoId(3)), None);
    let mut raw = file(4, "LEGACY.NEF");
    let jpeg = file(5, "LEGACY.JPG");
    raw.capture_provenance = CaptureProvenance::Unknown;
    c.apply(Op::Batch { ops: vec![Op::AddPhoto { photo: Box::new(raw) }, Op::AddPhoto { photo: Box::new(jpeg) }] }).unwrap();
    assert_eq!(c.companion_of(PhotoId(5)), Some(PhotoId(4)));
}

/// Both the journal replay and the compacted catalog must retain an explicit library choice.
#[test]
fn library_settings_survive_replay_and_snapshot() {
    let store = MemStore::new();
    let (mut journal, mut c, _) = Journal::open(Box::new(store.clone())).unwrap();
    let settings = LibrarySettings { pairs: true, stack_gap_ms: 4_000 };
    let op = Op::SetLibrarySettings { settings };
    c.apply(op.clone()).unwrap();
    journal.append(&[op]).unwrap();
    drop(journal);

    let (mut journal, c, _) = Journal::open(Box::new(store.clone())).unwrap();
    assert_eq!(*c.settings(), settings);
    journal.snapshot(&c).unwrap();
    drop(journal);

    let (_, c, _) = Journal::open(Box::new(store)).unwrap();
    assert_eq!(*c.settings(), settings);
}

/// Recently Deleted counts and lists one tombstone per exposure, just as All Photos does.
#[test]
fn pair_tombstones_stay_together() {
    let mut c = library(vec![file(1, "DSC_1.NEF"), file(2, "DSC_1.JPG")]);
    c.apply(Op::Batch { ops: vec![Op::SetDeleted { id: PhotoId(1), deleted: true }, Op::SetDeleted { id: PhotoId(2), deleted: true }] }).unwrap();
    pairs_agree(&c).unwrap();
    assert_eq!(c.library_counts().deleted, 1);
    assert_eq!(c.query(&Filter { deleted: true, ..Default::default() }, &Sort::default()), vec![PhotoId(1)]);
}

/// A file-side touch still names the shown lead as well as its actual file ID,
/// even when the operation does not carry a tally aspect.
#[test]
fn a_companion_touch_also_names_its_shown_photo() {
    let mut c = library(vec![file(1, "DSC_1.NEF"), file(2, "DSC_1.JPG")]);
    assert_eq!(c.companion_of(PhotoId(2)), Some(PhotoId(1)));
    let before = c.revision;
    c.apply(Op::SetLensChecked { id: PhotoId(2), checked: "probe".into() }).unwrap();
    assert_eq!(c.photos_touched_since(before), Some(vec![PhotoId(1), PhotoId(2)]));
}

/// The display flag describes an exposure, never overwrites an original.
#[test]
fn mixed_companions_have_conservative_exposure_flags() {
    let raw = PhotoId(1);
    let jpeg = PhotoId(2);
    let mut c = Catalog::new();
    let mut r = file(1, "same.NEF");
    let mut j = file(2, "same.JPG");
    r.flag = Flag::Reject;
    j.flag = Flag::Pick;
    c.apply(Op::Batch { ops: vec![Op::AddPhoto { photo: Box::new(r) }, Op::AddPhoto { photo: Box::new(j) }] }).unwrap();
    assert!(!c.settings().pairs);
    let f = |flag| Filter { flag: Some(flag), ..Default::default() };
    let sort = Sort { key: SortKey::Flag, ascending: false, ..Default::default() };
    let mut listing = Listing::of(&c, f(Flag::Pick), sort, false);
    for (other, expected, search) in [
        (Flag::Pick, Flag::Pick, "picks"),
        (Flag::None, Flag::None, "undecided"),
        (Flag::Reject, Flag::Reject, "rejects"),
        (Flag::Pick, Flag::Pick, "picks"),
    ] {
        c.apply(Op::SetFlag { id: jpeg, flag: other }).unwrap();
        listing.refresh(&c, None);
        assert_eq!(c.exposure_flag(raw), expected);
        assert_eq!(c.exposure_flag(jpeg), expected);
        assert_eq!(c.photo(raw).unwrap().flag, Flag::Reject);
        assert_eq!(c.photo(jpeg).unwrap().flag, other);
        assert_eq!(shown(&c, search), vec![1]);
        for flag in [Flag::Pick, Flag::None, Flag::Reject] {
            let matches = if flag == expected { vec![raw] } else { vec![] };
            assert_eq!(c.query(&f(flag), &sort), matches);
            assert_eq!(c.count(&Filter { flags: vec![flag], ..Default::default() }), matches.len());
        }
        let expected_listing = if expected == Flag::Pick { vec![raw] } else { Vec::new() };
        assert_eq!(listing.photos().as_slice(), expected_listing.as_slice());
        let counts = c.library_counts();
        assert_eq!((counts.total, counts.picks, counts.rejects), (1, usize::from(expected == Flag::Pick), usize::from(expected == Flag::Reject)));
        assert_eq!(c.count(&Filter { missing: Some("flag".into()), ..Default::default() }), usize::from(expected == Flag::None));
        let rule = RuleSet {
            mode: crate::rules::Match::All,
            rules: vec![crate::rules::Rule::Field { field: "flag".into(), op: "is".into(), value: serde_json::json!("pick") }],
        };
        assert_eq!(c.count(&Filter { rule_set: Some(rule), ..Default::default() }), usize::from(expected == Flag::Pick));
    }
}

#[test]
fn exposure_flag_order_follows_a_hidden_companion_edit() {
    let mut c = library(vec![file(1, "z.NEF"), file(2, "z.JPG"), file(3, "a.NEF")]);
    let sort = Sort { key: SortKey::Flag, ascending: false, ..Default::default() };
    let f = Filter::default();
    let mut list = Listing::of(&c, f.clone(), sort, false);
    c.apply(Op::SetFlag { id: PhotoId(3), flag: Flag::Pick }).unwrap();
    assert_eq!(c.query(&f, &sort), vec![PhotoId(3), PhotoId(1)]);
    list.refresh(&c, None);
    assert_eq!(list.photos().as_slice(), &[PhotoId(3), PhotoId(1)]);
    c.apply(Op::SetFlag { id: PhotoId(2), flag: Flag::Pick }).unwrap();
    assert_eq!(c.query(&f, &sort), vec![PhotoId(1), PhotoId(3)]);
    list.refresh(&c, None);
    assert_eq!(list.photos().as_slice(), &[PhotoId(1), PhotoId(3)]);
}

#[test]
fn known_filesystem_fallback_is_not_contrary_capture_time_for_same_exposure() {
    let mut raw = file(1, "same.nef");
    raw.capture_provenance = CaptureProvenance::RecordedMetadata;
    let mut jpeg = file(2, "same.jpg");
    jpeg.captured = Some("2026-04-03T10:00:00".into());
    jpeg.capture_provenance = CaptureProvenance::RecordedMetadata;
    let mut c = library(vec![raw, jpeg]);
    assert_eq!(c.companion_of(PhotoId(2)), None, "conflicting genuine capture dates are contrary evidence");
    let date = c.photo(PhotoId(2)).unwrap().captured.clone();
    let inverse = c.apply(Op::SetCaptureProvenance { id: PhotoId(2), captured: date.clone(), provenance: CaptureProvenance::FileModified }).unwrap();
    assert_eq!(c.companion_of(PhotoId(2)), Some(PhotoId(1)), "same-stem pair is not split by a known fallback date");
    assert_eq!(c.photo(PhotoId(2)).unwrap().captured, date, "displayed fallback stays as stored");
    assert_eq!(c.photos().count(), 2);
    assert_eq!(c.stops().photos(), 1);
    assert_eq!(Catalog::from_snapshot(&c.to_snapshot()).unwrap().companion_of(PhotoId(2)), Some(PhotoId(1)));
    c.apply(inverse).unwrap();
    assert_eq!(c.companion_of(PhotoId(2)), None);
    assert_eq!(c.stops().photos(), 2);
}
