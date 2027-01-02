//! A library in segments ([`crate::segments`]): the same catalog as in one file, a snapshot that writes what changed,
//! files that are missing or damaged, and the earlier states it keeps. (What a crash leaves: `tests_crash`.)

use std::collections::BTreeMap;
use std::sync::Arc;

use lightcraft_develop::{DevelopSettings, Mask, MaskComponent, MaskOp, MaskShape, SegMask};
use proptest::prelude::*;

use crate::journal::{LIGHTCRAFT_VERSION, LOG, SNAPSHOT, decode_record};
use crate::segments::{SPAN, thin};
use crate::*;

const ALWAYS_SEGMENTS: usize = 0;

fn drive() -> MemStore {
    MemStore { folders: true, ..Default::default() }
}

fn open_with(files: &MemStore, inline_settings: usize, progress: &Arc<LoadProgress>) -> Result<(Journal, Catalog, LoadReport)> {
    let policy = SnapshotPolicy { inline_settings, ..Default::default() };
    Journal::open_with(Box::new(files.clone()), policy, progress, || Err(CatalogError::Invalid("no old denoise settings here".into())))
}

fn open(files: &MemStore) -> (Journal, Catalog, LoadReport) {
    open_with(files, ALWAYS_SEGMENTS, &Arc::default()).unwrap()
}

fn open_mended(files: &MemStore) -> (Journal, Catalog, LoadReport) {
    let policy = SnapshotPolicy { inline_settings: ALWAYS_SEGMENTS, ..Default::default() };
    let no_old_settings = || Err(CatalogError::Invalid("no old denoise settings here".into()));
    Journal::open_mended(Box::new(files.clone()), policy, &Arc::default(), no_old_settings).unwrap()
}

fn all_files(m: &MemStore) -> BTreeMap<String, Vec<u8>> {
    m.files.lock().unwrap().clone()
}

/// The segment files (with the one for the albums and keywords), not the points.
fn segment_files(m: &MemStore) -> Vec<String> {
    all_files(m).into_keys().filter(|n| n.starts_with(SEGMENTS_FOLDER) && !n.contains("/point-") && !n.contains("/kept-")).collect()
}

fn change(j: &mut Journal, c: &mut Catalog, ops: Vec<Op>) {
    for op in &ops {
        c.apply(op.clone()).unwrap();
    }
    j.append(&ops).unwrap();
}

fn photo(id: u64) -> Photo {
    Photo::new(PhotoId(id), Source::File { path: format!("/p/{id}.NEF") }, &format!("{id}.NEF"), "NEF", 6000, 4000, "2026-01-01")
}

fn add(p: Photo) -> Op {
    Op::AddPhoto { photo: Box::new(p) }
}

/// One photo in each of `n` segments.
fn spread(n: u64) -> Vec<Op> {
    (0..n).map(|k| add(photo(k * SPAN + 1))).collect()
}

fn settings(exposure: f64, temp: f64, grid: Option<u8>) -> Arc<DevelopSettings> {
    let mut d = DevelopSettings::default();
    d.light.exposure = exposure;
    d.wb.temp = temp;
    if let Some(value) = grid {
        let logits: Vec<f32> = (0..1024).map(|k| if k % 7 == usize::from(value) { 4.0 } else { -4.0 }).collect();
        let seg = Some(SegMask::from_logits(32, &logits));
        let hint = vec![lightcraft_geom::Point::new(0.5, 0.5)];
        let shape = MaskShape::Object { hint, exclude: vec![], seg, detail: vec![], edge: 0.0 };
        d.masks.push(Mask { id: 1, components: vec![MaskComponent { name: None, op: MaskOp::Add, invert: false, shape }], ..Default::default() });
    }
    Arc::new(d)
}

/// An edit as the Edit panel makes it: the settings, and the History step that repeats them.
fn edit(id: u64, settings: Arc<DevelopSettings>) -> Op {
    let (id, label) = (PhotoId(id), "Edit".to_string());
    let step = HistoryStep { label: label.clone(), settings: settings.clone(), start: false };
    Op::Batch { ops: vec![Op::SetDevelop { id, settings, label, edited: Some("2026-02-01".into()) }, Op::PushHistory { id, step }] }
}

/// Settings that are easily mistaken for one another: a zero that is negative, a white balance of its own, one mask on
/// several photos.
fn any_settings() -> impl Strategy<Value = Arc<DevelopSettings>> {
    let number = |a: f64, b: f64| prop::sample::select(vec![0.0, -0.0, a, b, 0.1 + 0.2]);
    (number(1.0, 2.0), number(5200.0, 5201.0), prop::option::of(0u8..2)).prop_map(|(e, t, g)| settings(e, t, g))
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 40, ..Default::default() })]

    /// Whatever its photos hold, a library in segments is read as the catalog it was, to the last digit and sign.
    #[test]
    fn a_library_in_segments_is_the_catalog_it_was(
        photos in prop::collection::vec((1u64..4 * SPAN, prop::collection::vec(any_settings(), 0..4), any::<bool>()), 1..12),
        rating in 0u8..6,
    ) {
        let m = drive();
        let (mut j, mut c, _) = open(&m);
        let photos: BTreeMap<u64, _> = photos.into_iter().map(|(id, edits, more)| (id, (edits, more))).collect();
        for (id, (edits, more)) in photos {
            let mut p = photo(id);
            p.rating = rating;
            if more {
                p.meta = Meta { camera: "Z 8".into(), title: "A \"title\"\n".into(), gps: Some((-0.0, 12.5)), keywords: vec!["a|b".into()], ..Default::default() };
                p.import_look = edits.first().cloned();
                p.versions = edits.iter().map(|s| Version { name: "V".into(), created: "2026".into(), settings: s.clone(), auto: false }).collect();
            }
            change(&mut j, &mut c, vec![add(p)]);
            for s in edits {
                change(&mut j, &mut c, vec![edit(id, s)]);
            }
        }
        // the log alone, then the segments
        prop_assert_eq!(open(&m).1.to_snapshot(), c.to_snapshot());
        j.snapshot(&c).unwrap();
        let (_, back, r) = open(&m);
        prop_assert_eq!((r.replayed, r.repaired.len()), (0, 0));
        prop_assert_eq!(back.to_snapshot(), c.to_snapshot());
        prop_assert!(!segment_files(&m).is_empty());
    }
}

#[test]
fn a_snapshot_writes_the_segments_that_changed() {
    let m = drive();
    let (mut j, mut c, _) = open(&m);
    change(&mut j, &mut c, spread(6));
    j.snapshot(&c).unwrap();
    let first = segment_files(&m);
    let whole = j.snapshot_bytes();

    // one photo: one segment. An album: none
    let rating = Op::SetRating { id: PhotoId(SPAN + 1), rating: 3 };
    change(&mut j, &mut c, vec![rating]);
    assert!(j.snapshot_cost() < whole / 2, "{} of {whole}", j.snapshot_cost());
    j.snapshot(&c).unwrap();
    let second = segment_files(&m);
    assert_eq!(second.iter().filter(|f| !first.contains(f)).count(), 1, "{second:?}");
    let mut album = Album::new(AlbumId(1), "Best");
    album.photos = vec![PhotoId(1)];
    change(&mut j, &mut c, vec![Op::AddAlbum { album }]);
    j.snapshot(&c).unwrap();
    let third = segment_files(&m);
    let new: Vec<_> = third.iter().filter(|f| !second.contains(f)).collect();
    assert!(new.len() == 1 && new[0].contains("tables"), "{new:?}");

    // after a reopen what is on disk is known, and what the log changed since
    change(&mut j, &mut c, vec![Op::RemovePhoto { id: PhotoId(1) }, add(photo(9 * SPAN))]);
    drop(j);
    let (mut j, c, _) = open(&m);
    j.snapshot(&c).unwrap();
    let last = segment_files(&m);
    let new = last.iter().filter(|f| !third.contains(f) && !f.contains("tables")).count();
    assert_eq!(new, 1, "one is new, and one has no photos left and no file: {last:?}");
    drop(j);
    assert_eq!(open(&m).1.to_snapshot(), c.to_snapshot());
}

/// Segments are taken over by when they changed, so a catalog that went its own way from the one on disk, or never came
/// from it, must not pass its photos off as those on disk.
#[test]
fn a_catalog_that_went_its_own_way_is_saved_as_it_is() {
    let m = drive();
    let (mut j, mut c, _) = open(&m);
    change(&mut j, &mut c, spread(3));
    let mut other = c.clone();
    let rate = |rating| Op::SetRating { id: PhotoId(1), rating };
    change(&mut j, &mut c, vec![rate(1)]);
    j.snapshot(&c).unwrap();
    other.apply(rate(5)).unwrap();
    let mut separate = Catalog::new();
    for op in spread(2) {
        separate.apply(op).unwrap();
    }
    for other in [other, separate, c] {
        j.snapshot(&other).unwrap();
        assert_eq!(open(&m).1.to_snapshot(), other.to_snapshot());
    }
}

/// A library stays one file while it is small, is taken apart when it has grown, and put together when it has shrunk.
#[test]
fn a_library_moves_between_one_file_and_segments_as_it_grows_and_shrinks() {
    let m = drive();
    let (mut j, mut c, _) = open_with(&m, 3, &Arc::default()).unwrap();
    let mut seen = Vec::new();
    let steps = [spread(3), vec![add(photo(5 * SPAN))], vec![Op::SetRating { id: PhotoId(1), rating: 1 }], vec![Op::RemovePhoto { id: PhotoId(1) }]];
    for ops in steps {
        change(&mut j, &mut c, ops);
        j.snapshot(&c).unwrap();
        seen.push(m.get(SNAPSHOT).unwrap().windows(9).any(|w| w == b"\"catalog\""));
        let (again, back, _) = open_with(&m, 3, &Arc::default()).unwrap();
        assert_eq!((again.log_records(), back.to_snapshot()), (0, c.to_snapshot()));
    }
    assert_eq!(seen, [true, false, false, true], "in one file");
}

#[test]
fn a_file_that_is_missing_short_or_damaged_is_named_and_nothing_is_written() {
    let m = drive();
    let (mut j, mut c, _) = open(&m);
    change(&mut j, &mut c, spread(3));
    j.snapshot(&c).unwrap();
    change(
        &mut j,
        &mut c,
        (0..3)
            .map(|k| Op::SetRating { id: PhotoId(k * SPAN + 1), rating: 2 })
            .chain([Op::SetLabelName { label: ColorLabel::Red, name: Some("Print".into()) }])
            .collect(),
    );
    j.snapshot(&c).unwrap();
    let saved = c.to_snapshot();
    change(&mut j, &mut c, vec![Op::SetRating { id: PhotoId(1), rating: 4 }]);
    drop(j);
    let whole = all_files(&m);
    let live = crate::segments::names_in(&whole[SNAPSHOT]).into_iter().map(|f| format!("{SEGMENTS_FOLDER}/{f}")).chain([SNAPSHOT.to_string()]);
    let flip = |data: &mut Vec<u8>| {
        let at = data.len() / 2;
        data[at] ^= 1;
    };
    let harms: [(&str, &dyn Fn(&mut Vec<u8>)); 4] =
        [("damaged", &flip), ("not as long|damaged", &|d| d.truncate(d.len() - 9)), ("not as long|damaged", &|d| d.clear()), ("missing", &|_| ())];
    for (file, (why, harm)) in live.flat_map(|f| harms.iter().map(move |h| (f.clone(), h))) {
        let mut files = whole.clone();
        match *why {
            "missing" => drop(files.remove(&file)),
            _ => harm(files.get_mut(&file).unwrap()),
        }
        let m = MemStore { files: Arc::new(files.clone().into()), folders: true, background: false };
        let Err(CatalogError::Damaged(d)) = open_with(&m, ALWAYS_SEGMENTS, &Arc::default()).map(|_| ()) else { panic!("{file} {why}") };
        assert!(d.file == file && why.split('|').any(|why| d.why.contains(why)), "{file} {why}: {d}");
        let photos = file.contains("/00000").then(|| {
            let k: u64 = file.split(['/', '-']).nth(1).unwrap().parse().unwrap();
            (k * SPAN, (k + 1) * SPAN - 1)
        });
        assert_eq!(d.photos, photos, "{file}");
        assert_eq!(all_files(&m), files, "{file} {why}");

        // the way out: that file alone is as it was at the save before, and nothing else is lost
        let (mut j, mut back, r) = open_mended(&m);
        assert_eq!(r.lost.iter().map(|l| (&l.file, l.photos, l.gone)).collect::<Vec<_>>(), [(&file, photos, 0)], "{why}");
        assert_eq!((r.damaged, r.failed, r.replayed), (None, 0, 1));
        let inside = |id: PhotoId| photos.is_some_and(|(first, last)| (first..=last).contains(&id.0));
        let expected = |p: &Photo| if inside(p.id) && p.id != PhotoId(1) { 0 } else { c.photo(p.id).unwrap().rating };
        assert!(back.photos.len() == 3 && back.photos().all(|p| p.rating == expected(p)), "{file} {why}");
        assert_eq!(back.label_names == c.label_names, !file.contains("tables"), "{file} {why}");
        change(&mut j, &mut back, vec![Op::SetRating { id: PhotoId(1), rating: 5 }]);
        j.snapshot(&back).unwrap();
        drop(j);
        assert_eq!(open(&m).1.to_snapshot(), back.to_snapshot());

        // the damaged library is still there: with the file from a backup, so is all that was in it
        if file != SNAPSHOT {
            let points = Journal::points(&mut m.clone()).unwrap();
            let was = points.iter().find(|p| p.kept).expect("it is kept");
            assert_eq!(was.missing, usize::from(*why != "damaged"), "{file} {why}");
            m.set(&file, whole[&file].clone());
            let was = Journal::open_point(&mut m.clone(), &was.name, &Arc::default()).unwrap();
            assert_eq!(was.to_snapshot(), saved);
        } else if *why != "missing" {
            assert!(all_files(&m).iter().any(|(name, data)| name.starts_with("catalog.snap.damaged-") && *data == files[&file]));
        }
    }
}

/// What no save has whole is gone, and only that: the other photos are there, with the changes since that were made to
/// them together with one that is gone.
#[test]
fn a_library_that_lost_a_file_all_its_states_share_opens_without_it() {
    for (lost, photos) in [("000001-", Some((SPAN, 2 * SPAN - 1))), ("tables-", None)] {
        let m = drive();
        let (mut j, mut c, _) = open(&m);
        let mut album = Album::new(AlbumId(1), "Best");
        album.photos = vec![PhotoId(1), PhotoId(SPAN + 1)];
        change(&mut j, &mut c, spread(3).into_iter().chain([Op::AddAlbum { album }]).collect());
        j.snapshot(&c).unwrap();
        change(&mut j, &mut c, vec![Op::SetRating { id: PhotoId(1), rating: 2 }]);
        j.snapshot(&c).unwrap();
        let rate = |k: u64| Op::SetRating { id: PhotoId(k * SPAN + 1), rating: 4 };
        change(&mut j, &mut c, vec![Op::Batch { ops: vec![rate(1), rate(2)] }]);
        drop(j);
        let file = segment_files(&m).into_iter().find(|name| name.contains(lost)).unwrap();
        let bytes = m.files.lock().unwrap().remove(&file).unwrap();

        let (mut j, mut back, r) = open_mended(&m);
        let gone = u64::from(photos.is_some());
        assert_eq!(r.lost, [Lost { file: file.clone(), photos, as_of: None, gone }]);
        let ratings: Vec<u8> = back.photos().map(|p| p.rating).collect();
        assert_eq!(ratings, if gone == 1 { vec![2, 4] } else { vec![2, 4, 4] });
        assert_eq!(back.album(AlbumId(1)).is_some(), gone == 1);
        for rating in 0..4 {
            change(&mut j, &mut back, vec![Op::SetRating { id: PhotoId(1), rating }]);
            j.snapshot(&back).unwrap();
        }
        drop(j);
        assert_eq!(open(&m).1.to_snapshot(), back.to_snapshot());

        // found again, it completes the library that was set aside
        let kept = Journal::points(&mut m.clone()).unwrap().into_iter().find(|p| p.kept).unwrap();
        assert_eq!(kept.missing, 1);
        m.set(&file, bytes);
        let was = Journal::open_point(&mut m.clone(), &kept.name, &Arc::default()).unwrap();
        assert_eq!((was.len(), was.album(AlbumId(1)).map(|a| a.photos.len())), (3, Some(2)));
    }
}

/// A library with nothing wrong is opened as it is.
#[test]
fn a_whole_library_needs_no_mending() {
    for inline_settings in [ALWAYS_SEGMENTS, 1000] {
        let m = drive();
        let (mut j, mut c, _) = open_with(&m, inline_settings, &Arc::default()).unwrap();
        change(&mut j, &mut c, spread(3));
        j.snapshot(&c).unwrap();
        change(&mut j, &mut c, spread(5).split_off(3));
        drop(j);
        let files = all_files(&m);
        let (_, back, r) = open_mended(&m);
        assert_eq!((back.to_snapshot(), r.lost, r.replayed), (c.to_snapshot(), vec![], 2));
        assert_eq!(all_files(&m), files);
    }
}

/// A manifest is a file like any other: one made up to name files elsewhere, or to skip changes, isn't followed.
#[test]
fn a_manifest_names_files_of_its_folder_and_nothing_else() {
    let m = drive();
    let (mut j, mut c, _) = open(&m);
    change(&mut j, &mut c, spread(2));
    j.snapshot(&c).unwrap();
    drop(j);
    let text = String::from_utf8(m.get(SNAPSHOT).unwrap()).unwrap();
    let name = crate::segments::names_in(text.as_bytes()).remove(1);
    m.set("elsewhere.seg", m.get(&format!("{SEGMENTS_FOLDER}/{name}")).unwrap());
    let resealed = |text: String| {
        let body = text.rsplit_once(",\"sum\":").unwrap().0;
        format!("{body},\"sum\":{}}}\n", crc32fast::hash(body.as_bytes()))
    };
    m.set(SNAPSHOT, resealed(text.clone()).into_bytes());
    assert_eq!(open(&m).1.to_snapshot(), c.to_snapshot(), "(sealed as the journal does)");
    for text in [
        resealed(text.replace(&name, "../elsewhere.seg")),
        resealed(text.replace(&name, "/elsewhere.seg")),
        resealed(text.replace("\"photos\":2", "\"photos\":3")),
        text.replace("\"seq\":2", "\"seq\":9"),
    ] {
        m.set(SNAPSHOT, text.into_bytes());
        assert!(matches!(open_with(&m, ALWAYS_SEGMENTS, &Arc::default()), Err(CatalogError::Damaged(d)) if d.file == SNAPSHOT));
    }
}

/// A file goes missing while the library is open: the next snapshot writes everything, as the photos are all in memory.
#[test]
fn a_segment_lost_while_the_library_is_open_is_written_again() {
    let m = drive();
    let (mut j, mut c, _) = open(&m);
    change(&mut j, &mut c, spread(3));
    j.snapshot(&c).unwrap();
    let lost = segment_files(&m).remove(1);
    m.files.lock().unwrap().remove(&lost).unwrap();
    change(&mut j, &mut c, vec![Op::SetRating { id: PhotoId(1), rating: 1 }]);
    j.snapshot(&c).unwrap();
    assert_eq!(open(&m).1.to_snapshot(), c.to_snapshot());
}

/// A snapshot on its own thread that fails leaves what changed for the next one, with what changed meanwhile.
#[test]
fn what_a_failed_background_snapshot_was_to_write_is_written_by_the_next() {
    let m = MemStore { background: true, ..drive() };
    let (mut j, mut c, _) = open(&m);
    change(&mut j, &mut c, spread(4));
    j.snapshot(&c).unwrap();
    change(&mut j, &mut c, vec![Op::SetRating { id: PhotoId(1), rating: 1 }]);
    let lost = segment_files(&m).remove(2);
    let kept = m.files.lock().unwrap().remove(&lost).unwrap();
    j.snapshot_in_background(&c).unwrap();
    change(&mut j, &mut c, vec![Op::SetRating { id: PhotoId(SPAN + 1), rating: 2 }]);
    assert!(j.wait().is_err());
    m.set(&lost, kept);
    assert_eq!(open(&m).1.to_snapshot(), c.to_snapshot(), "nothing is lost");
    j.snapshot_in_background(&c).unwrap();
    j.wait().unwrap();
    drop(j);
    let (j, back, _) = open(&m);
    assert_eq!((j.log_records(), back.to_snapshot()), (0, c.to_snapshot()));
}

#[test]
fn a_change_to_many_photos_logs_their_settings_once() {
    let m = drive();
    let (mut j, mut c, _) = open(&m);
    change(&mut j, &mut c, (1..=60).map(|id| add(photo(id))).collect());
    let one = settings(1.5, 5000.0, Some(200));
    let lengths = [1, 60].map(|n| {
        let before = m.get(LOG).unwrap().len();
        let ops = (1..=n).map(|id| edit(id, one.clone())).collect();
        change(&mut j, &mut c, vec![Op::Batch { ops }]);
        m.get(LOG).unwrap().len() - before
    });
    let whole = serde_json::to_string(&*one).unwrap().len();
    assert!(lengths[0] < whole + whole / 2, "one edit: {} bytes for settings of {whole}", lengths[0]);
    assert!(lengths[1] < whole * 12, "60 edits: {} bytes for settings of {whole}", lengths[1]);
    assert_eq!(open(&m).1.to_snapshot(), c.to_snapshot());

    // what it doesn't say of itself is another version's, not damage
    let log = String::from_utf8(m.get(LOG).unwrap()).unwrap();
    let line = log.lines().last().unwrap();
    let (at, body) = line.split_once(",\"op\":").unwrap();
    let body = body.strip_suffix('}').unwrap().replacen("{\"grids\":", "{\"grids\":[],\"more\":", 1);
    let seq = at.split([':', ',']).nth(1).unwrap();
    let newer = format!("{{\"seq\":{seq},\"crc\":{},\"op\":{body}}}", crc32fast::hash(body.as_bytes()));
    assert!(decode_record(line).is_some() && decode_record(&newer).is_none());
    m.set(LOG, log.replace(line, &newer).into_bytes());
    assert!(matches!(open_with(&m, ALWAYS_SEGMENTS, &Arc::default()), Err(CatalogError::Newer(_))));
}

#[test]
fn opening_says_how_far_it_has_come() {
    let m = drive();
    let (mut j, mut c, _) = open(&m);
    change(&mut j, &mut c, spread(5));
    j.snapshot(&c).unwrap();
    drop(j);
    let progress = Arc::default();
    open_with(&m, ALWAYS_SEGMENTS, &progress).unwrap();
    assert_eq!((progress.loaded(), progress.total(), progress.upgrading()), (5, Some(5), false));

    // a library of LightCraft's is read before it can say how many there are, then written anew
    assert!(matches!(c.lightroom_identity(), crate::lightroom_identity::LightroomIdentity::Ready(_)));
    let mut authored_old = c.clone();
    authored_old.lightroom_identity = crate::lightroom_identity::LightroomIdentity::LegacyUnadopted;
    let old =
        format!("{{\"format\":\"lightcraft-catalog\",\"version\":{LIGHTCRAFT_VERSION},\"seq\":5,\"catalog\":{}}}\n", authored_old.to_snapshot());
    let m = drive();
    m.set(SNAPSHOT, old.into_bytes());
    let progress = Arc::default();
    open_with(&m, ALWAYS_SEGMENTS, &progress).unwrap();
    assert_eq!((progress.loaded(), progress.total(), progress.upgrading()), (5, None, true));
}

/// A library that is saved several times a day for two months: there is always a state of a moment ago, one of each of
/// the last days and one of each of the last weeks, and not many of them.
#[test]
fn earlier_states_thin_out_with_age() {
    const DAY: i64 = 86_400;
    let start = 20_000 * DAY;
    let mut points: Vec<i64> = Vec::new();
    for hour in (0..60 * 24).step_by(3) {
        let now = start + hour * 3600;
        points.insert(0, now);
        let stay = thin(&points.iter().map(|at| (*at, false)).collect::<Vec<_>>(), now);
        let mut stay = stay.into_iter();
        points.retain(|_| stay.next().unwrap());
        let within = |from: i64, to: i64| points.iter().any(|at| (now - to * DAY..now - from * DAY).contains(at) || *at == now);
        let days = (now - start) / DAY;
        assert!((0..days.min(6)).all(|d| within(d, d + 2)), "each day of the last week: {points:?}");
        assert!((0..(days / 7).min(3)).all(|w| within(w * 7, w * 7 + 14)), "each week of the last month: {points:?}");
        assert!(points.len() < 20 && points.iter().filter(|at| **at > now - DAY).count() <= 8, "{points:?}");
    }
    assert!(points.iter().all(|at| *at > start + 25 * DAY), "nothing older than a month: {points:?}");

    // what the library was before it was put back stays a month, however many are newer
    let day = |d: i64| start + d * DAY;
    let many: Vec<(i64, bool)> = (0..9).map(|k| (day(40) - k, false)).chain([(day(17), true), (day(17) - 1, false), (day(2), true)]).collect();
    assert_eq!(thin(&many, day(40))[9..], [true, false, false]);
}

/// A clock that was a year ahead for a while doesn't make the states of that time the newest.
#[test]
fn a_wrong_clock_does_not_cost_the_newest_states() {
    let mut m = drive();
    let now = 1_800_000_000;
    let save = |m: &mut MemStore, seq: u64, at: i64| crate::segments::write_whole(m, b"{}", (seq, 1), at, "").unwrap();
    (1..7).for_each(|k| save(&mut m, k, now + 365 * 86_400 + k as i64));
    (7..15).for_each(|k| save(&mut m, k, now + k as i64));
    let points: Vec<u64> = Journal::points(&mut m).unwrap().iter().map(|p| p.seq).collect();
    assert!(points.starts_with(&[14, 13, 12, 11, 10]), "{points:?}");
    assert!(points.len() < 9, "{points:?}");
}

#[test]
fn an_earlier_state_is_opened_to_look_at_and_the_library_put_back_to_it() {
    let m = drive();
    let (mut j, mut c, _) = open(&m);
    change(&mut j, &mut c, spread(3));
    j.snapshot(&c).unwrap();
    let then = c.to_snapshot();
    change(&mut j, &mut c, vec![Op::RemovePhoto { id: PhotoId(1) }, add(photo(7 * SPAN))]);
    let before = c.to_snapshot();

    let points = Journal::points(&mut m.clone()).unwrap();
    assert_eq!((points.len(), points[0].photos, points[0].seq, points[0].kept), (1, 3, 3, false));
    let files = all_files(&m);
    assert_eq!(Journal::open_point(&mut m.clone(), &points[0].name, &Arc::default()).unwrap().to_snapshot(), then);
    assert_eq!(all_files(&m), files, "looking writes nothing");
    for name in ["point-99.seg", "../catalog.snap", "catalog.snap", ""] {
        assert!(Journal::open_point(&mut m.clone(), name, &Arc::default()).is_err(), "{name}");
        assert!(j.restore(&c, name, &Arc::default()).is_err(), "{name}");
    }

    let mut back = j.restore(&c, &points[0].name, &Arc::default()).unwrap();
    assert_eq!(back.to_snapshot(), then);
    change(&mut j, &mut back, vec![Op::SetRating { id: PhotoId(1), rating: 2 }]);
    drop(j);
    let (mut j, back, _) = open(&m);
    assert_eq!(back.photo(PhotoId(1)).unwrap().rating, 2);

    // and forth: what it was is there
    let kept = Journal::points(&mut m.clone()).unwrap().into_iter().find(|p| p.kept).unwrap();
    assert_eq!(j.restore(&back, &kept.name, &Arc::default()).unwrap().to_snapshot(), before);
    drop(j);
    assert_eq!(open(&m).1.to_snapshot(), before);
}

#[test]
fn segmented_library_settings_survive_snapshot_and_reopen() {
    let m = drive();
    let (mut j, mut c, _) = open(&m);
    change(&mut j, &mut c, spread(3));
    j.snapshot(&c).unwrap();
    let settings = LibrarySettings { pairs: true, stack_gap_ms: 4_000 };
    change(&mut j, &mut c, vec![Op::SetLibrarySettings { settings }]);
    j.snapshot(&c).unwrap();
    assert!(!segment_files(&m).is_empty());
    drop(j);
    let (_, back, report) = open(&m);
    assert_eq!(report.replayed, 0);
    assert_eq!(*back.settings(), settings);
    assert_eq!(back.len(), 3);
}

#[test]
fn a_backup_reuses_verified_segments_and_retains_the_earlier_point() {
    let source = drive();
    let mut backup = drive();
    let (mut j, mut c, _) = open(&source);
    change(&mut j, &mut c, spread(3));
    let first = j.backup_to(&c, &mut backup, &Arc::default()).unwrap();
    assert_eq!(first.photos, 3);
    assert!(first.copied_segments >= 3);
    assert_eq!(first.reused_segments, 0);
    change(&mut j, &mut c, vec![Op::SetRating { id: PhotoId(1), rating: 4 }]);
    let second = j.backup_to(&c, &mut backup, &Arc::default()).unwrap();
    assert!(second.reused_segments >= 2);
    let earlier = Journal::open_point(&mut backup, &first.point, &Arc::default()).unwrap();
    let latest = Journal::open_point(&mut backup, &second.point, &Arc::default()).unwrap();
    assert_eq!(earlier.photo(PhotoId(1)).unwrap().rating, 0);
    assert_eq!(latest.photo(PhotoId(1)).unwrap().rating, 4);

    let dst = drive();
    let (mut target, empty, _) = open(&dst);
    let restored = target.restore_catalog(&empty, latest).unwrap();
    assert_eq!(restored.photo(PhotoId(1)).unwrap().rating, 4);
    let kept = target.earlier_points().unwrap().into_iter().find(|p| p.kept).unwrap();
    assert_eq!(kept.photos, 0, "even an empty pre-restore catalog is retained");
    let undone = target.restore(&restored, &kept.name, &Arc::default()).unwrap();
    assert!(undone.is_empty());
}

#[test]
fn a_conflicting_backup_segment_is_refused_and_not_overwritten() {
    let source = drive();
    let mut backup = drive();
    let (mut j, mut c, _) = open(&source);
    change(&mut j, &mut c, spread(3));
    let _ = j.backup_to(&c, &mut backup, &Arc::default()).unwrap();
    let file = segment_files(&backup).into_iter().find(|n| n.contains("000000-")).unwrap();
    backup.set(&file, b"do not overwrite".to_vec());
    let points = Journal::points(&mut backup).unwrap().len();
    assert!(j.backup_to(&c, &mut backup, &Arc::default()).is_err());
    assert_eq!(Journal::points(&mut backup).unwrap().len(), points);
    assert_eq!(backup.read(&file).unwrap().unwrap(), b"do not overwrite");
}

/// One replay record contains both the metadata edit and its desired XMP mirror.
/// Coalescing changes the version; neither losing a receipt nor an obsolete
/// completion can discard newer work. Compaction preserves the acknowledgement
/// tombstone so a later edit never reuses the old version.
#[test]
fn xmp_intent_survives_replay_compaction_and_stale_ack() {
    for files in [MemStore::new(), drive()] {
        let (mut j, mut c, _) = open(&files);
        let id = PhotoId(1);
        change(&mut j, &mut c, vec![add(photo(id.0))]);
        let first = c.queue_xmp(id).unwrap();
        change(&mut j, &mut c, vec![Op::Batch { ops: vec![Op::SetRating { id, rating: 2 }, first] }]);
        assert_eq!(j.log_records(), 2);
        drop(j);
        let (mut j, mut c, _) = open(&files);
        assert_eq!(c.photo(id).unwrap().rating, 2);
        let v1 = c.xmp_pending(id).unwrap();
        let next = c.queue_xmp(id).unwrap();
        change(&mut j, &mut c, vec![Op::Batch { ops: vec![Op::SetRating { id, rating: 4 }, next] }]);
        let v2 = c.xmp_pending(id).unwrap();
        assert!(v2 > v1);
        change(&mut j, &mut c, vec![Catalog::ack_xmp(id, v1)]);
        assert_eq!(c.xmp_pending(id), Some(v2));
        j.snapshot(&c).unwrap();
        drop(j);
        let (mut j, mut c, _) = open(&files);
        assert_eq!(c.xmp_pending(id), Some(v2));
        assert_eq!(c.photo(id).unwrap().rating, 4);
        change(&mut j, &mut c, vec![Catalog::ack_xmp(id, v2)]);
        assert_eq!(c.xmp_pending(id), None);
        j.snapshot(&c).unwrap();
        drop(j);
        let (mut j, mut c, _) = open(&files);
        assert_eq!(c.xmp_pending(id), None);
        let next = c.queue_xmp(id).unwrap();
        change(&mut j, &mut c, vec![next]);
        let v3 = c.xmp_pending(id).unwrap();
        assert!(v3 > v2);
        change(&mut j, &mut c, vec![Catalog::ack_xmp(id, v2)]);
        assert_eq!(c.xmp_pending(id), Some(v3));
    }
}

#[test]
fn failed_metadata_batch_rolls_back_xmp_intent() {
    let mut c = Catalog::new();
    let id = PhotoId(1);
    c.apply(add(photo(id.0))).unwrap();
    let before = c.to_snapshot();
    let queued = c.queue_xmp(id).unwrap();
    let failed = c.apply(Op::Batch { ops: vec![queued, Op::SetRating { id, rating: 6 }] });
    assert!(failed.is_err());
    assert_eq!(c.xmp_pending(id), None);
    assert_eq!(c.to_snapshot(), before);
}

/// User history contains only metadata. Its inverse cannot rewind an already
/// published intent, so late receipts remain stale across ordinary undo/redo.
#[test]
fn xmp_generations_are_not_user_undo_history() {
    let mut c = Catalog::new();
    let id = PhotoId(1);
    c.apply(add(photo(id.0))).unwrap();
    let queued = c.queue_xmp(id).unwrap();
    assert!(c.apply_new(Op::Batch { ops: vec![Op::SetRating { id, rating: 2 }, queued.clone()] }).is_err());
    assert_eq!(c.photo(id).unwrap().rating, 0);
    assert_eq!(c.xmp_pending(id), None);
    let undo = c.apply_new(Op::SetRating { id, rating: 2 }).unwrap();
    c.apply(queued).unwrap();
    let v1 = c.xmp_pending(id).unwrap();
    let redo = c.apply(undo).unwrap();
    let new_intent = c.queue_xmp(id).unwrap();
    c.apply(new_intent).unwrap();
    let v2 = c.xmp_pending(id).unwrap();
    assert!(v2 > v1);
    c.apply(Catalog::ack_xmp(id, v1)).unwrap();
    assert_eq!(c.xmp_pending(id), Some(v2));
    assert_eq!(c.photo(id).unwrap().rating, 0);
    c.apply(redo).unwrap();
    let new_intent = c.queue_xmp(id).unwrap();
    c.apply(new_intent).unwrap();
    let v3 = c.xmp_pending(id).unwrap();
    assert!(v3 > v2);
    c.apply(Catalog::ack_xmp(id, v2)).unwrap();
    assert_eq!(c.xmp_pending(id), Some(v3));
    assert_eq!(c.photo(id).unwrap().rating, 2);
}

/// An obsolete prepared queue operation is not an acknowledgement. If it
/// cannot advance the generation, the enclosing metadata transaction fails
/// and rolls back rather than changing metadata with no matching new intent.
#[test]
fn stale_xmp_queue_refuses_whole_metadata_transaction() {
    let mut c = Catalog::new();
    let id = PhotoId(1);
    c.apply(add(photo(id.0))).unwrap();
    let old = c.queue_xmp(id).unwrap();
    c.apply(old.clone()).unwrap();
    let current = c.xmp_pending(id);
    assert!(c.apply(Op::Batch { ops: vec![Op::SetRating { id, rating: 4 }, old] }).is_err());
    assert_eq!(c.photo(id).unwrap().rating, 0);
    assert_eq!(c.xmp_pending(id), current);
}

/// Restoring an earlier catalog changes catalog metadata, not originals.
/// Old automatic-write requests cannot be resurrected or reuse a newer receipt.
#[test]
fn restoring_a_point_retires_historical_xmp_requests_without_generation_reuse() {
    let files = drive();
    let (mut j, mut c, _) = open(&files);
    let id = PhotoId(1);
    change(&mut j, &mut c, vec![add(photo(id.0))]);
    let first = c.queue_xmp(id).unwrap();
    change(&mut j, &mut c, vec![Op::Batch { ops: vec![Op::SetRating { id, rating: 2 }, first] }]);
    j.snapshot(&c).unwrap();
    let point = j.earlier_points().unwrap().first().unwrap().name.clone();
    let second = c.queue_xmp(id).unwrap();
    change(&mut j, &mut c, vec![Op::Batch { ops: vec![Op::SetRating { id, rating: 4 }, second] }]);
    let latest = c.xmp_pending(id).unwrap();
    let restored = j.restore(&c, &point, &Arc::default()).unwrap();
    assert_eq!(restored.photo(id).unwrap().rating, 2);
    assert_eq!(restored.xmp_pending(id), None);
    drop(j);
    let (mut j, mut c, _) = open(&files);
    assert_eq!(c.xmp_pending(id), None);
    let next = c.queue_xmp(id).unwrap();
    change(&mut j, &mut c, vec![next]);
    let new = c.xmp_pending(id).unwrap();
    assert!(new > latest);
    change(&mut j, &mut c, vec![Catalog::ack_xmp(id, latest)]);
    assert_eq!(c.xmp_pending(id), Some(new));
}
