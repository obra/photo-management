//! The stops kept up to date, and what is counted of them, beside the ones made anew from the photos themselves.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use chrono::{NaiveDate, NaiveDateTime};
use lightcraft_cull::Key;
use lightcraft_cull::stops::{Hint, Shot, Stops, looks_alike, split};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use super::*;
use crate::columns::ROWS;
use crate::columns::tests::{Dice, filter, library, op};
use crate::tallies::{DayTally, Tallies};
use crate::tally::AlbumTally;
use crate::tests_pairs::time_parts;

/// The capture time in milliseconds, and whether it says the second.
fn at_ms(p: &Photo) -> Option<(i64, bool)> {
    let captured = p.captured.as_deref()?.trim();
    let parts = time_parts(Some(captured));
    let part = |i: usize, none: u32| parts.get(i).copied().unwrap_or(none);
    let year = parts.first().filter(|_| captured.len() >= 4 && !(parts[0] == 0 && parts.len() == 1))?;
    // (a day the month doesn't have is so many days after its first)
    let day = NaiveDate::from_ymd_opt(*year as i32, part(1, 1), 1)? + chrono::Days::new(u64::from(part(2, 1)) - 1);
    let time: NaiveDateTime = day.and_hms_opt(part(3, 0), part(4, 0), part(5, 0))?;
    let fraction: String = captured.get(20..).unwrap_or_default().chars().take_while(char::is_ascii_digit).chain("000".chars()).take(3).collect();
    let ms = if parts.len() == 6 && captured[19..].starts_with('.') { fraction.parse().unwrap() } else { 0 };
    Some((time.and_utc().timestamp_millis() + ms, parts.len() == 6))
}

/// Independently decode the explicit recorded offset from text; the scalar
/// stops oracle does not call the production Photo method or derived columns.
fn scalar_recorded_offset(p: &Photo) -> Option<i32> {
    if p.capture_provenance != CaptureProvenance::RecordedMetadata {
        return None;
    }
    let stamp = p.captured.as_deref()?.trim_ascii();
    let (local, offset) = if let Some(local) = stamp.strip_suffix('Z') {
        (local, 0)
    } else {
        let split = stamp.len().checked_sub(6)?;
        let local = stamp.get(..split)?;
        let zone = stamp.get(split..)?;
        let [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] = zone.as_bytes() else { return None };
        if zone == "-00:00" || ![h1, h2, m1, m2].into_iter().all(u8::is_ascii_digit) {
            return None;
        }
        let number = |a: u8, b: u8| i32::from(a - b'0') * 10 + i32::from(b - b'0');
        let (hours, minutes) = (number(*h1, *h2), number(*m1, *m2));
        if hours >= 24 || minutes >= 60 {
            return None;
        }
        (local, (hours * 3600 + minutes * 60) * if *sign == b'-' { -1 } else { 1 })
    };
    let main = local.get(..19)?;
    if !main.bytes().zip(b"0000-00-00T00:00:00").all(|(ch, pattern)| if *pattern == b'0' { ch.is_ascii_digit() } else { ch == *pattern }) {
        return None;
    }
    let fraction = local.get(19..)?;
    if !fraction.is_empty() && !fraction.strip_prefix('.').is_some_and(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(main.get(0..4)?.parse().ok()?, main.get(5..7)?.parse().ok()?, main.get(8..10)?.parse().ok()?)?;
    date.and_hms_opt(main.get(11..13)?.parse().ok()?, main.get(14..16)?.parse().ok()?, main.get(17..19)?.parse().ok()?)?;
    Some(offset)
}

/// The number `kept` for `text`, which no other text has.
fn numbered(numbers: &mut HashMap<String, u32>, texts: &mut HashMap<u32, String>, text: String, kept: u32) -> u32 {
    assert_eq!(texts.entry(kept).or_insert_with(|| text.clone()), &text);
    assert_eq!(*numbers.entry(text).or_insert(kept), kept);
    kept
}

/// The facts of the photos the library shows, read from the photos. Only which number stands for a camera and a folder is
/// the columns' to say: photos of two of them taken in one moment go in the order of those.
fn shots(c: &Catalog) -> Vec<Shot> {
    let photos: Vec<&Arc<Photo>> = c.photos().filter(|p| p.in_library() && c.companion_of(p.id).is_none()).collect();
    let shown = |id: &PhotoId| photos.iter().any(|p| p.id == *id);
    let stack_of = |id: PhotoId| c.stacks().find(|s| s.photos.contains(&id)).map(|s| s.id);
    let columns = c.columns();
    let (mut bodies, mut folders) = (<(HashMap<_, _>, HashMap<_, _>)>::default(), <(HashMap<_, _>, HashMap<_, _>)>::default());
    let mut shot = |p: &Photo| {
        let row = columns.row_of(p.id).and_then(|row| columns.chunks[row / ROWS].row(row % ROWS)).unwrap();
        let time = at_ms(p);
        let serial = p.meta.serial_number.trim().to_lowercase();
        let model = format!("{} {}", p.meta.make.trim(), p.meta.camera.trim()).to_lowercase();
        let body = if serial.trim_matches('0').is_empty() { format!("model {model}") } else { format!("serial {serial}") };
        let folder = match &p.source {
            Source::File { path } => crate::query::folder_key(&path[..path.rfind(['/', '\\']).map_or(0, |at| at + 1)]),
            _ => String::new(),
        };
        let stem = p.file_name.rsplit_once('.').map_or(&*p.file_name, |(stem, _)| stem);
        let digits = stem.split(|c: char| !c.is_ascii_digit()).rfind(|run| !run.is_empty());
        let hand = stack_of(p.id).filter(|stack| photos.iter().filter(|o| shown(&o.id) && stack_of(o.id) == Some(*stack)).count() > 1);
        Shot {
            key: p.id.0,
            at_ms: time.map(|(at, _)| at),
            clock_untrusted: p.capture_provenance == crate::CaptureProvenance::FileModified,
            recorded_offset_seconds: scalar_recorded_offset(p),
            body: numbered(&mut bodies.0, &mut bodies.1, format!("{:?} {body}", p.kind == MediaKind::Video), row.body),
            folder: numbered(&mut folders.0, &mut folders.1, folder, columns.folders.first(row.folder)),
            number: digits.map(|run| run[run.len().saturating_sub(9)..].parse().unwrap()),
            bias_thirds: p.meta.exposure_bias.map(|b| (b * 3.0).round() as i8),
            hint: match p.stop_hint {
                StopHint::Break => Hint::Break,
                StopHint::Join => Hint::Join,
                StopHint::None if time.is_some_and(|(_, to_the_second)| !to_the_second) => Hint::Break,
                StopHint::None => Hint::None,
            },
            hand: hand.map(|stack| stack.0 as u32),
        }
    };
    let mut shots: Vec<_> = photos.iter().map(|p| shot(p)).collect();
    scalar_camera_lanes(c, &photos, &mut shots);
    shots
}

/// Independent, deliberately simple reference for the derived automatic camera lanes.
/// Work from the visible Photo records and scalar shot facts. Unlike the production
/// range index and cached map, use complete grouping, pairwise model checks, and a
/// linear search of every known sample for every component. No production lane code.
type ScalarModel = (String, String);
type ScalarScope = (u32, ScalarModel);
type ScalarPattern = (ScalarScope, String, String, usize);

struct ScalarCandidate {
    row: usize,
    time: i64,
    number: u32,
    subsecond: bool,
    offset: Option<i32>,
    body: Option<u32>,
}

fn scalar_model(p: &Photo) -> Option<ScalarModel> {
    (!matches!(p.kind, MediaKind::Video) && !p.meta.camera.trim().is_empty())
        .then(|| (p.meta.make.trim().to_lowercase(), p.meta.camera.trim().to_lowercase()))
}

fn scalar_scope(p: &Photo, shot: &Shot, model: ScalarModel) -> Option<ScalarScope> {
    let Source::File { path } = &p.source else { return None };
    let last = path.rsplit_once(['/', '\\'])?.1;
    (!matches!(last, "" | "." | "..")).then_some((shot.folder, model))
}

fn scalar_clock(p: &Photo) -> Option<(bool, Option<i32>)> {
    let text = p.captured.as_deref()?.trim();
    let prefix = text.get(..19)?;
    // A real, complete capture clock, not the permissive browsing date key.
    if prefix.bytes().enumerate().any(|(i, b)| {
        let separator = match i {
            4 | 7 => Some(b'-'),
            10 => Some(b'T'),
            13 | 16 => Some(b':'),
            _ => None,
        };
        separator.map_or(!b.is_ascii_digit(), |want| b != want)
    }) {
        return None;
    }
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(text) {
        return Some((parsed.timestamp_subsec_millis() != 0, Some(parsed.offset().local_minus_utc())));
    }
    NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").ok().map(|parsed| (parsed.and_utc().timestamp_subsec_millis() != 0, None))
}

fn scalar_pattern(p: &Photo, scope: ScalarScope) -> Option<(ScalarPattern, u32)> {
    let stem = p.file_name.rsplit_once('.').map_or(p.file_name.as_str(), |(stem, _)| stem);
    let digits = stem.split(|ch: char| !ch.is_ascii_digit()).rfind(|run| !run.is_empty())?;
    if digits.len() > 9 || digits.len() == stem.len() {
        return None;
    }
    let at = stem.rfind(digits)?;
    let suffix = &stem[at + digits.len()..];
    Some(((scope, stem[..at].to_lowercase(), suffix.to_lowercase(), digits.len()), digits.parse().ok()?))
}

fn scalar_incompatible(models: &[ScalarModel]) -> bool {
    models.iter().enumerate().any(|(i, a)| models[..i].iter().any(|b| a.1 != b.1 || (!a.0.is_empty() && !b.0.is_empty() && a.0 != b.0)))
}

#[derive(Default)]
struct ScalarEvidence {
    known_models: BTreeMap<u32, Vec<ScalarModel>>,
    known_clock: Vec<(ScalarScope, i64, u32)>,
}

fn scalar_inputs(photos: &[&Arc<Photo>], shots: &[Shot]) -> (BTreeMap<ScalarPattern, Vec<ScalarCandidate>>, ScalarEvidence) {
    let mut patterns: BTreeMap<ScalarPattern, Vec<ScalarCandidate>> = BTreeMap::new();
    let mut evidence = ScalarEvidence::default();
    for (row, (photo, shot)) in photos.iter().zip(shots.iter()).enumerate() {
        let serial = photo.meta.serial_number.trim();
        let body = (!serial.chars().all(|ch| ch == '0')).then_some(shot.body);
        let Some(model) = scalar_model(photo) else { continue };
        if let Some(body) = body {
            evidence.known_models.entry(body).or_default().push(model.clone());
        }
        if photo.capture_provenance == crate::CaptureProvenance::FileModified {
            continue;
        }
        let Some(scope) = scalar_scope(photo, shot, model) else { continue };
        let Some((subsecond, offset)) = scalar_clock(photo) else { continue };
        let Some(time) = shot.at_ms else { continue };
        if let Some(body) = body {
            evidence.known_clock.push((scope.clone(), time, body));
        }
        if let Some((pattern, number)) = scalar_pattern(photo, scope) {
            patterns.entry(pattern).or_default().push(ScalarCandidate { row, time, number, subsecond, offset, body });
        }
    }
    (patterns, evidence)
}

fn scalar_camera_lanes(c: &Catalog, photos: &[&Arc<Photo>], shots: &mut [Shot]) {
    let (patterns, evidence) = scalar_inputs(photos, shots);
    let rules = c.settings().stop_rules();
    let gap = rules.gap_ms.clamp(0, 2_000);
    let mut isolated = u32::MAX;
    let floor = c.columns().pools.body.len();
    for ((scope, ..), mut candidates) in patterns {
        if candidates.iter().all(|candidate| candidate.body.is_some()) {
            continue;
        }
        candidates.sort_by_key(|candidate| (candidate.time, candidate.number, shots[candidate.row].key));
        let mut start = 0;
        while start < candidates.len() {
            let mut end = start + 1;
            while end < candidates.len() && candidates[end].time - candidates[end - 1].time <= gap {
                end += 1;
            }
            scalar_component(&candidates[start..end], &scope, &evidence, &rules, shots, &mut isolated, floor);
            start = end;
        }
    }
}

fn scalar_component(
    rows: &[ScalarCandidate],
    scope: &ScalarScope,
    evidence: &ScalarEvidence,
    rules: &lightcraft_cull::stops::Rules,
    shots: &mut [Shot],
    isolated: &mut u32,
    floor: usize,
) {
    let gap = rules.gap_ms.clamp(0, 2_000);
    let interval = rows[0].time.saturating_sub(gap)..=rows[rows.len() - 1].time.saturating_add(gap);
    let local: BTreeSet<u32> = evidence
        .known_clock
        .iter()
        .filter(|(other_scope, time, _)| other_scope == scope && interval.contains(time))
        .map(|(_, _, body)| *body)
        .collect();
    let alias = scalar_positive_alias(rows, &local, rules);
    let ambiguous = local.len() > 1
        || alias.is_some_and(|body| {
            evidence.known_models.get(&body).is_some_and(|models| scalar_incompatible(models))
                || scalar_compatible_make_veto(scope, &interval, evidence, body)
        });
    for row in rows.iter().filter(|row| row.body.is_none()) {
        let shot = &mut shots[row.row];
        if ambiguous {
            // Allocate in canonical pattern/time order, even for a row with
            // manual authority, to keep the splitter's ephemeral tie order.
            if (*isolated as usize) >= floor {
                if shot.hand.is_none() && shot.hint == Hint::None {
                    shot.body = *isolated;
                }
                *isolated = isolated.saturating_sub(1);
            }
        } else if let Some(body) = alias
            && shot.hand.is_none()
        {
            // Keep the actual explicit Break/Join hint on this camera.
            shot.body = body;
        }
    }
}

/// Independent veto: brute-force every known sample of this folder/model
/// and the inclusive local interval. An absent make on either side is
/// compatible, but only a *different serial* can veto an exact positive alias.
fn scalar_compatible_make_veto(scope: &ScalarScope, interval: &std::ops::RangeInclusive<i64>, evidence: &ScalarEvidence, body: u32) -> bool {
    let (folder, (make, model)) = scope;
    evidence.known_clock.iter().any(|((other_folder, (other_make, other_model)), time, other_body)| {
        other_body != &body && interval.contains(time) && other_folder == folder && other_model == model && (make.is_empty() || other_make.is_empty())
    })
}

fn scalar_positive_alias(rows: &[ScalarCandidate], local: &BTreeSet<u32>, rules: &lightcraft_cull::stops::Rules) -> Option<u32> {
    if local.len() != 1 {
        return None;
    }
    let body = *local.first()?;
    let first = rows.first()?;
    let last = rows.last()?;
    let consecutive = rows.iter().enumerate().all(|(i, row)| row.number == first.number + i as u32);
    (rows.iter().any(|row| row.body == Some(body))
        && rows.len() <= rules.max_frames
        && last.time - first.time <= rules.max_span_ms
        && rows.iter().any(|row| row.subsecond)
        && rows.iter().all(|row| row.offset == first.offset)
        && consecutive)
        .then_some(body)
}

fn frames(stops: &Stops) -> Vec<Vec<Key>> {
    (0..stops.len()).map(|i| stops.frames(i).to_vec()).collect()
}

fn anew(c: &Catalog, hashes: &HashMap<PhotoId, u64>) -> Stops {
    let alike = |a, b| Some(looks_alike(*hashes.get(&PhotoId(a))?, *hashes.get(&PhotoId(b))?));
    split(&shots(c), &c.settings().stop_rules(), &alike)
}

/// The stops kept are the ones the photos make now, and their number stays as long as they do.
pub(crate) fn stops_agree(c: &Catalog) -> std::result::Result<(), TestCaseError> {
    let anew = anew(c, &HashMap::new());
    prop_assert_eq!(frames(&c.stops()), frames(&anew));
    for p in c.photos() {
        prop_assert_eq!(c.stop_of(p.id), anew.stop_of(p.id.0));
    }
    Ok(())
}

/// What is counted of a list and by its days is what going through its photos counts.
pub(crate) fn tallies_agree(c: &Catalog, views: &[(Filter, Sort)]) -> std::result::Result<(), TestCaseError> {
    for pair in views.windows(2) {
        let [(source, _), (shown, _)] = pair else { continue };
        let photos = c.query(shown, &Sort::default());
        let flagged = |flag| photos.iter().filter(|id| c.photo(**id).is_some_and(|p| p.flag == flag)).count();
        let stops = c.stops();
        let mut in_stops: BTreeMap<usize, usize> = BTreeMap::new();
        photos.iter().filter_map(|id| stops.stop_of(id.0)).for_each(|stop| *in_stops.entry(stop).or_default() += 1);
        let asked = Tallies {
            photos: photos.len(),
            stacks: in_stops.values().filter(|n| **n > 1).count(),
            picked: flagged(Flag::Pick),
            rejected: flagged(Flag::Reject),
            undecided: flagged(Flag::None),
            hidden: c.query(source, &Sort::default()).iter().filter(|id| !photos.contains(id)).count(),
        };
        prop_assert_eq!(c.tallies(source, shown), asked, "{:?} in {:?}", shown, source);

        let mut days: BTreeMap<Option<NaiveDate>, (usize, usize)> = BTreeMap::new();
        for p in photos.iter().filter_map(|id| c.photo(*id)) {
            let parts = time_parts(p.captured.as_deref());
            let day = if let [y, m, d, ..] = parts[..] { NaiveDate::from_ymd_opt(y as i32, m, d) } else { None };
            let of = days.entry(day).or_default();
            *of = (of.0 + 1, of.1 + usize::from(p.flag == Flag::None));
        }
        let asked: Vec<DayTally> = days.into_iter().map(|(day, (photos, undecided))| DayTally { day, photos, undecided }).collect();
        prop_assert_eq!(c.calendar(shown), asked, "{:?}", shown);
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    /// With pictures that look alike, as their hashes come in and change, and through any ops: the stops, and the lists and the
    /// album counts that ask how large they are.
    #[test]
    fn stops_follow_the_photos_and_their_pictures(seed in any::<u64>()) {
        follow_stops_seed(seed)?;
    }
}

#[test]
fn named_album_listing_after_random_edit_regression() {
    follow_stops_seed(12042596204703332994).unwrap();
}

fn follow_stops_seed(seed: u64) -> std::result::Result<(), TestCaseError> {
    let d = &mut Dice(seed);
    let mut c = library(d);
    let mut hashes: HashMap<PhotoId, u64> = HashMap::new();
    let burst = |text: &str| Filter { text: text.into(), ..Default::default() };
    let _ = c.apply(Op::AddAlbum { album: Album { smart: Some(Box::new(burst("burst:2+ -picks"))), ..Album::new(AlbumId(90), "Bursts") } });
    let _ = c.apply(Op::AddAlbum { album: Album { smart: Some(Box::new(burst("import:last OR album:best"))), ..Album::new(AlbumId(91), "Last") } });
    let mut views: Vec<(Filter, bool)> =
        ["burst:2+", "burst:1 undecided", "import:last", "album:best", "album:last"].into_iter().map(|text| (burst(text), d.one_in(2))).collect();
    views.push((filter(d, 2), false));
    let list = |c: &Catalog, (filter, stacked): &(Filter, bool)| Listing::of(c, filter.clone(), Sort::default(), *stacked);
    let mut lists: Vec<Listing> = views.iter().map(|view| list(&c, view)).collect();
    let mut tally = AlbumTally::of(&c);
    let (mut last, mut generation) = (frames(&c.stops()), c.stops_generation());
    let mut edits = Vec::new();
    for step in 0..16 {
        match d.roll(5) {
            0 => {
                let new: Vec<(PhotoId, u64)> =
                    (0..d.roll(6)).map(|_| (PhotoId(d.roll(24) as u64 + 1), if d.one_in(3) { u64::MAX } else { 1 << d.roll(3) })).collect();
                hashes.extend(new.iter().copied());
                c.add_look_hashes(&new);
            }
            1 => {
                hashes.retain(|_, _| !d.one_in(4));
                c.set_look_hashes(Arc::new(hashes.clone()));
            }
            _ => {
                let edit = op(d, &c);
                edits.push(match &edit {
                    Op::AddPhoto { photo } => format!("{step}: AddPhoto {:?}", photo.id),
                    _ => format!("{step}: {edit:?}"),
                });
                let _ = c.apply(edit);
            }
        }
        if d.one_in(3) {
            continue;
        }
        let now = frames(&c.stops());
        prop_assert_eq!(&now, &frames(&anew(&c, &hashes)), "step {}", step);
        prop_assert!(now == last || c.stops_generation() != generation, "step {}: a change is told", step);
        (last, generation) = (now, c.stops_generation());
        for (followed, view) in lists.iter_mut().zip(&views) {
            followed.refresh(&c, None);
            let fresh = list(&c, view);
            if followed.photos() != fresh.photos() {
                eprintln!("edits: {edits:#?}");
                eprintln!("albums: {:#?}", c.albums().collect::<Vec<_>>());
                eprintln!(
                    "fresh vs scalar: {:?}",
                    fresh.photos().iter().map(|id| (*id, view.0.matches(c.photo(*id).unwrap(), &c))).collect::<Vec<_>>()
                );
            }
            prop_assert_eq!(followed.photos().clone(), fresh.photos().clone(), "step {}: {:?}", step, view);
        }
        if !tally.update(&c) {
            tally = AlbumTally::of(&c);
        }
        let made = AlbumTally::of(&c);
        prop_assert_eq!(tally.counts(), made.counts(), "step {}", step);
    }
    Ok(())
}

/// An edit that has nothing to do with the stops leaves them where they are.
#[test]
fn a_flag_leaves_the_stops_alone() {
    let d = &mut Dice(11);
    let mut c = library(d);
    let (before, generation) = (c.stops(), c.stops_generation());
    let id = c.photos().next().unwrap().id;
    c.apply(Op::SetFlag { id, flag: Flag::Pick }).unwrap();
    assert!(Arc::ptr_eq(&before, &c.stops()) && c.stops_generation() == generation);
}

/// Scans that say only their year are no burst, whatever they are called.
#[test]
fn photos_that_say_only_the_day_are_stops_of_their_own() {
    let mut c = Catalog::new();
    for id in 1..=6 {
        let mut p =
            Photo::new(PhotoId(id), Source::File { path: format!("/scans/{id}.jpg") }, &format!("{id}.jpg"), "JPEG", 60, 40, "2026-01-01T00:00:00");
        p.captured = Some(if id < 4 { "1987".into() } else { "1987-06-01T10:00:00".into() });
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    assert_eq!(frames(&c.stops()), [vec![1], vec![2], vec![3], vec![4, 5, 6]]);
}

/// Like an on-disk snapshot just deserialized and assigned a session's unique
/// revision range by Session::open_library: old change history is unknown.
/// All photos are authored metadata; no source files exist or are read.
fn rebased_stop_fixture() -> Catalog {
    let mut catalog = Catalog::new();
    for (id, capture) in [(2, "2026-01-01T10:00:00"), (3, "2026-01-01T10:00:15"), (5, "2026-01-01T10:00:40")] {
        let name = format!("IMG_{id:04}.JPG");
        let mut p = Photo::new(PhotoId(id), Source::File { path: format!("/authored-stop-cache/{name}") }, &name, "JPEG", 1200, 800, capture);
        p.captured = Some(capture.into());
        catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    let mut loaded: Catalog = serde_json::from_value(serde_json::to_value(catalog).unwrap()).unwrap();
    loaded.revision = 1 << 32;
    assert!(loaded.photos_changed_since(loaded.revision, crate::stops::READS).is_none(), "load rebase deliberately leaves prior history unknown");
    loaded
}

fn assert_stop_cache_reused(c: &Catalog, before: &Arc<Stops>, generation: u64) {
    for _ in 0..4 {
        assert_eq!(c.stops_generation(), generation, "unchanged stop partition must not be reconstructed");
        assert!(Arc::ptr_eq(before, &c.stops()), "reuse exact derived partition, not just equivalent frames");
    }
}

#[test]
fn rebased_loaded_catalog_reuses_exact_stops_without_known_history() {
    let c = rebased_stop_fixture();
    let (first, generation) = c.stops_now();
    assert_eq!(frames(&first), [vec![2], vec![3], vec![5]]);
    assert_stop_cache_reused(&c, &first, generation);
    // Reuse is not permission to treat history since a rebase as known.
    assert!(c.photos_changed_since(c.revision, crate::stops::READS).is_none());
}

#[test]
fn stop_snapshot_reuse_does_not_skip_changed_epoch_rules_or_columns() {
    let mut c = rebased_stop_fixture();
    let (first, first_generation) = c.stops_now();
    assert_stop_cache_reused(&c, &first, first_generation);

    // Unknown history across a second external revision conservatively
    // rebuilds once, even with the same photos; do not broad-follow it.
    c.revision += 1 << 32;
    let (rebased, rebased_generation) = c.stops_now();
    assert!(!Arc::ptr_eq(&first, &rebased) && rebased_generation > first_generation);
    assert_eq!(frames(&rebased), frames(&first));
    assert_stop_cache_reused(&c, &rebased, rebased_generation);

    // A stop-rule edit must not reuse a partition built for old rules.
    let new_settings = LibrarySettings { stack_gap_ms: 20_000, ..*c.settings() };
    c.apply(Op::SetLibrarySettings { settings: new_settings }).unwrap();
    let (ruled, ruled_generation) = c.stops_now();
    assert_eq!(ruled.rules(), &new_settings.stop_rules());
    assert!(!Arc::ptr_eq(&rebased, &ruled) && ruled_generation > rebased_generation);
    assert_eq!(frames(&ruled), frames(&anew(&c, &HashMap::new())));
    assert_ne!(frames(&ruled), frames(&rebased), "fixture must exercise actual new stop grouping");
    assert_stop_cache_reused(&c, &ruled, ruled_generation);

    // Add PhotoId(1) below the first allocated row (2), not an existing
    // reserved gap. This is a valid lower ID, e.g. an Undo restoration.
    // Columns::append cannot insert before the first ID and must rebuild.
    let columns_before = c.columns().generation;
    let mut p =
        Photo::new(PhotoId(1), Source::File { path: "/authored-stop-cache/extra.JPG".into() }, "extra.JPG", "JPEG", 1200, 800, "2026-01-02T10:00:00");
    p.captured = Some("2026-01-02T10:00:00".into());
    c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    let (changed, changed_generation) = c.stops_now();
    assert_ne!(c.columns().generation, columns_before, "fixture forces columns rebuild");
    assert!(changed_generation > ruled_generation && !Arc::ptr_eq(&ruled, &changed));
    assert_eq!(frames(&changed), frames(&anew(&c, &HashMap::new())));
    assert_stop_cache_reused(&c, &changed, changed_generation);
}

#[test]
fn stop_snapshot_reuse_does_not_ignore_changed_look_inputs_at_same_revision() {
    let mut c = rebased_stop_fixture();
    // Make the ordinary change history known without editing any stop inputs.
    c.apply(Op::SetFlag { id: PhotoId(2), flag: Flag::Pick }).unwrap();
    let (first, generation) = c.stops_now();
    let revision = c.revision;
    assert_stop_cache_reused(&c, &first, generation);

    // These are synthetic pre-supplied look codes, not computed from media.
    let inputs = [(PhotoId(2), 0x5555_5555_5555_5555u64), (PhotoId(3), 0x5555_5555_5555_5555u64)];
    c.add_look_hashes(&inputs);
    let (joined, joined_generation) = c.stops_now();
    let known: HashMap<PhotoId, u64> = inputs.into_iter().collect();
    assert_eq!(c.revision, revision, "look inputs do not advance catalog revision");
    assert_eq!(frames(&joined), frames(&anew(&c, &known)));
    assert_ne!(frames(&joined), frames(&first), "new look input changes actual grouping");
    assert!(joined_generation > generation);
    assert_stop_cache_reused(&c, &joined, joined_generation);

    c.remove_look_hash(PhotoId(3));
    let (split, split_generation) = c.stops_now();
    assert_eq!(c.revision, revision);
    assert_eq!(frames(&split), frames(&first));
    assert!(split_generation > joined_generation);
    assert_stop_cache_reused(&c, &split, split_generation);
}

#[test]
fn unchanged_odd_stack_snapshot_reuses_but_mutation_still_rebuilds() {
    let mut c = rebased_stop_fixture();
    // Model a damaged legacy snapshot with one member in two stacks, before
    // derived columns are built. Normal commands refuse this topology.
    for (stack, members) in [(1, vec![PhotoId(2), PhotoId(3)]), (2, vec![PhotoId(3), PhotoId(5)])] {
        let id = StackId(stack);
        c.stacks.insert(id, Stack { id, photos: members, collapsed: false });
    }
    assert!(c.columns().odd_stacks);
    let (first, generation) = c.stops_now();
    assert_stop_cache_reused(&c, &first, generation);

    c.apply(Op::SetCaptured { id: PhotoId(5), captured: Some("2026-01-03T10:00:00".into()) }).unwrap();
    let (changed, changed_generation) = c.stops_now();
    assert!(c.columns().odd_stacks);
    assert!(!Arc::ptr_eq(&first, &changed) && changed_generation > generation, "after an odd-stack mutation retain conservative full rebuild");
    assert_stop_cache_reused(&c, &changed, changed_generation);
}

#[test]
fn rebased_stop_snapshot_tracks_replaced_look_inputs_and_independent_clones() {
    let c = rebased_stop_fixture();
    let (first, generation) = c.stops_now();
    let known = HashMap::from([(PhotoId(2), 0x5555_5555_5555_5555u64), (PhotoId(3), 0x5555_5555_5555_5555u64)]);
    c.set_look_hashes(Arc::new(known.clone()));
    let (joined, joined_generation) = c.stops_now();
    assert_ne!(frames(&joined), frames(&first));
    assert!(joined_generation > generation);
    assert_eq!(frames(&joined), frames(&anew(&c, &known)));
    assert_stop_cache_reused(&c, &joined, joined_generation);
    // A new map object containing the same look input is not a new partition.
    c.set_look_hashes(Arc::new(known.clone()));
    assert_stop_cache_reused(&c, &joined, joined_generation);

    let mut branch = c.clone();
    assert_stop_cache_reused(&branch, &joined, joined_generation);
    branch.apply(Op::SetCaptured { id: PhotoId(3), captured: Some("2026-02-01T10:00:00".into()) }).unwrap();
    let changed = branch.stops();
    assert_eq!(frames(&changed), frames(&anew(&branch, &known)));
    assert_ne!(frames(&changed), frames(&joined));
    assert_stop_cache_reused(&c, &joined, joined_generation);
}

/// Build a real camera-clock fixture as metadata only. Different serials are
/// different bodies even if model, sequence and elapsed time are identical.
fn camera_lane_shot(id: u64, name: &str, folder: &str, serial: &str, fraction: u32, raw: bool) -> Photo {
    let capture = format!("2026-04-03T12:00:00.{fraction:03}+00:00");
    let mut p = Photo::new(
        PhotoId(id),
        Source::File { path: format!("/{folder}/{name}") },
        name,
        if raw { "DNG" } else { "JPEG" },
        1200,
        800,
        "2026-04-04T12:00:00",
    );
    p.kind = if raw { MediaKind::Raw } else { MediaKind::Image };
    p.captured = Some(capture);
    p.meta.make = "Authored".into();
    p.meta.camera = "Authored Burst body".into();
    p.meta.serial_number = serial.into();
    p
}

fn add_camera_shot(c: &mut Catalog, id: u64, serial: &str, fraction: u32) {
    let name = format!("IMG_{:04}.JPG", 99 + id);
    let p = camera_lane_shot(id, &name, "authored", serial, fraction, false);
    c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
}

fn sorted_camera_groups(c: &Catalog) -> Vec<Vec<u64>> {
    let mut groups = frames(&c.stops());
    groups.iter_mut().for_each(|g| g.sort_unstable());
    groups.sort_unstable();
    groups
}

fn assert_camera_groups(c: &Catalog, expected: &[Vec<u64>]) {
    assert_eq!(sorted_camera_groups(c), expected, "warm derived partition");
    let loaded = Catalog::from_snapshot(&c.to_snapshot()).unwrap();
    assert_eq!(sorted_camera_groups(&loaded), expected, "fresh snapshot-derived partition");
}

#[test]
fn intermittent_missing_body_serial_does_not_split_one_consecutive_camera_burst() {
    let mut c = Catalog::new();
    for (id, serial, subsec) in [(1, "one", 0), (2, "", 150), (3, "one", 300), (4, "000000", 450)] {
        add_camera_shot(&mut c, id, serial, subsec);
    }
    assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
    let before = c.stops();
    c.apply(Op::SetFlag { id: PhotoId(1), flag: Flag::Pick }).unwrap();
    c.apply(Op::SetFlag { id: PhotoId(4), flag: Flag::Reject }).unwrap();
    assert_eq!(c.photo(PhotoId(1)).unwrap().flag, Flag::Pick);
    assert_eq!(c.photo(PhotoId(4)).unwrap().flag, Flag::Reject);
    assert!(Arc::ptr_eq(&before, &c.stops()), "flags do not rebuild or alter camera lanes");
}

#[test]
fn two_known_serials_are_distinct_and_ambiguous_missing_serial_is_not_assigned() {
    let mut c = Catalog::new();
    for (id, serial, subsec) in [(1, "one", 0), (2, "", 150), (3, "two", 300), (4, "", 450), (5, "one", 600)] {
        add_camera_shot(&mut c, id, serial, subsec);
    }
    // Missing serials have evidence from both real serials in the local
    // consecutive sequence. Do not infer which camera took either missing row,
    // and do not form a spurious third camera's burst.
    assert_camera_groups(&c, &[vec![1, 5], vec![2], vec![3], vec![4]]);
}

#[test]
fn known_distinct_camera_serials_stay_distinct_even_with_identical_model_and_consecutive_times() {
    let mut c = Catalog::new();
    for (id, serial, subsec) in [(1, "one", 0), (2, "two", 150), (3, "one", 300), (4, "two", 450)] {
        add_camera_shot(&mut c, id, serial, subsec);
    }
    assert_camera_groups(&c, &[vec![1, 3], vec![2, 4]]);
}

#[test]
fn a_second_camera_an_hour_later_does_not_make_an_earlier_local_sequence_ambiguous() {
    let mut c = Catalog::new();
    for (id, serial, subsec) in [(1, "one", 0), (2, "", 150), (3, "one", 300), (4, "", 450)] {
        add_camera_shot(&mut c, id, serial, subsec);
    }
    let mut distant = camera_lane_shot(5, "IMG_0104.JPG", "authored", "two", 600, false);
    distant.captured = Some("2026-04-03T13:00:00.600+00:00".into());
    c.apply(Op::AddPhoto { photo: Box::new(distant) }).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4], vec![5]]);
}

#[test]
fn a_missing_serial_alias_is_reconsidered_on_late_ambiguous_capture_and_undo() {
    let mut c = Catalog::new();
    for (id, serial, subsec) in [(1, "one", 0), (2, "", 150), (3, "one", 300), (4, "", 450)] {
        add_camera_shot(&mut c, id, serial, subsec);
        let _ = c.stops();
    }
    assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
    let p = camera_lane_shot(5, "IMG_0104.JPG", "authored", "two", 600, false);
    let undo = c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    assert_camera_groups(&c, &[vec![1, 3], vec![2], vec![4], vec![5]]);
    c.apply(undo).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
}

#[test]
fn no_inferred_camera_alias_across_different_counter_patterns_or_nonconsecutive_sequences() {
    let mut c = Catalog::new();
    for (id, name, serial, subsec) in [(1, "IMG_0100.JPG", "one", 0), (2, "DSC_0101.JPG", "", 150), (3, "IMG_0500.JPG", "", 300)] {
        c.apply(Op::AddPhoto { photo: Box::new(camera_lane_shot(id, name, "authored", serial, subsec, false)) }).unwrap();
    }
    assert_ne!(c.stop_of(PhotoId(1)), c.stop_of(PhotoId(2)), "different counter prefix is contrary evidence");
    assert_ne!(c.stop_of(PhotoId(1)), c.stop_of(PhotoId(3)), "distant counter cannot establish missing body identity");
    let loaded = Catalog::from_snapshot(&c.to_snapshot()).unwrap();
    assert_eq!(sorted_camera_groups(&loaded), sorted_camera_groups(&c));
}

#[test]
fn inferred_missing_body_break_starts_a_new_stop_at_the_explicit_split() {
    let mut c = Catalog::new();
    for (id, serial, subsec) in [(1, "one", 0), (2, "", 150), (3, "one", 300), (4, "", 450)] {
        add_camera_shot(&mut c, id, serial, subsec);
    }
    assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
    // The user is splitting the inferred burst *before* row 2, rather
    // than peeling row 2 out and accidentally rejoining across the split.
    let undo = c.apply(Op::SetStopHint { id: PhotoId(2), hint: StopHint::Break }).unwrap();
    assert_camera_groups(&c, &[vec![1], vec![2, 3, 4]]);
    let join_undo = c.apply(Op::SetStopHint { id: PhotoId(2), hint: StopHint::Join }).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
    c.apply(join_undo).unwrap();
    assert_camera_groups(&c, &[vec![1], vec![2, 3, 4]]);
    c.apply(undo).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
}

#[test]
fn raw_jpeg_pairs_are_single_exposures_even_when_camera_body_serial_is_missing() {
    let mut c = Catalog::new();
    for linked in [false, true] {
        c.apply(Op::SetLibrarySettings { settings: LibrarySettings { pairs: linked, ..Default::default() } }).unwrap();
        if !linked {
            for (id, name, serial, fraction, raw) in [
                (1, "IMG_0100.DNG", "one", 0, true),
                (2, "IMG_0100.JPG", "one", 0, false),
                (3, "IMG_0101.DNG", "", 150, true),
                (4, "IMG_0101.JPG", "one", 150, false),
            ] {
                let p = camera_lane_shot(id, name, "authored", serial, fraction, raw);
                c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
            }
        }
        assert_eq!(c.companion_of(PhotoId(2)), Some(PhotoId(1)));
        assert_eq!(c.companion_of(PhotoId(4)), Some(PhotoId(3)));
        assert_camera_groups(&c, &[vec![1, 3]]);
        assert_eq!(c.stops().photos(), 2, "two exposures, not four physical files");
        assert_eq!(c.photos().count(), 4, "original records are not lost");
    }
}

/// One identifiable local body with alternating missing serials. All four
/// capture times and counter names are in one sequence.
fn intermittent_serial_catalog() -> Catalog {
    let mut c = Catalog::new();
    for (id, serial, subsec) in [(1, "one", 0), (2, "", 150), (3, "one", 300), (4, "", 450)] {
        add_camera_shot(&mut c, id, serial, subsec);
    }
    c
}

#[test]
fn close_same_model_second_body_is_ambiguous_even_with_another_or_unparseable_counter() {
    for competing_name in ["DSC_7777.JPG", "IMG_0102-copy.JPG", "camera-upload.JPG"] {
        let mut c = intermittent_serial_catalog();
        assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
        let other = camera_lane_shot(5, competing_name, "authored", "two", 200, false);
        let undo = c.apply(Op::AddPhoto { photo: Box::new(other) }).unwrap();
        // File renaming/naming conventions are not evidence that another
        // physical body in the same folder and capture interval is absent.
        // Both unknowns must abstain, not form a spurious third burst.
        assert_camera_groups(&c, &[vec![1, 3], vec![2], vec![4], vec![5]]);
        c.apply(undo).unwrap();
        assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
    }
}

#[test]
fn a_distant_other_counter_body_only_invalidates_an_alias_when_locally_edited() {
    let mut c = intermittent_serial_catalog();
    let mut other = camera_lane_shot(5, "DSC_7777.JPG", "authored", "two", 200, false);
    other.captured = Some("2026-04-03T13:00:00.200+00:00".into());
    c.apply(Op::AddPhoto { photo: Box::new(other) }).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4], vec![5]]);
    // Shift the competitor into the local interval after the preceding
    // partition is warm, and undo. The old and rebuilt lanes must agree.
    let undo = c.apply(Op::SetCaptured { id: PhotoId(5), captured: Some("2026-04-03T12:00:00.200+00:00".into()) }).unwrap();
    assert_camera_groups(&c, &[vec![1, 3], vec![2], vec![4], vec![5]]);
    c.apply(undo).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4], vec![5]]);
}

#[test]
fn serial_pool_collision_between_incompatible_camera_models_cannot_gain_missing_members() {
    let mut c = Catalog::new();
    for (id, serial, subsec) in [(1, "one", 0), (2, "", 150), (3, "one", 300)] {
        add_camera_shot(&mut c, id, serial, subsec);
    }
    assert_camera_groups(&c, &[vec![1, 2, 3]]);
    let mut other = camera_lane_shot(4, "DSC_7777.JPG", "authored", "one", 200, false);
    other.meta.make = "Different vendor".into();
    other.meta.camera = "Different model".into();
    let undo = c.apply(Op::AddPhoto { photo: Box::new(other) }).unwrap();
    // The legacy intern pool is serial-only, so the known rows are already
    // one body lane. Do not change that existing behavior in this narrow
    // fix, but never extend it with missing-serial row 2.
    assert_camera_groups(&c, &[vec![1, 3, 4], vec![2]]);
    c.apply(undo).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3]]);
}

#[test]
fn a_missing_make_is_not_an_incompatible_known_camera() {
    let mut c = intermittent_serial_catalog();
    let mut other = camera_lane_shot(5, "DSC_7777.JPG", "elsewhere", "one", 0, false);
    other.meta.make.clear();
    other.captured = Some("2026-04-03T13:00:00.000+00:00".into());
    c.apply(Op::AddPhoto { photo: Box::new(other) }).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4], vec![5]]);

    // Two distinct *known* makes for this model and serial are incompatible,
    // even when another record of that serial has an unknown make.
    let mut conflicting = camera_lane_shot(6, "DSC_8888.JPG", "elsewhere", "one", 0, false);
    conflicting.meta.make = "Another vendor".into();
    conflicting.captured = Some("2026-04-03T14:00:00.000+00:00".into());
    let undo = c.apply(Op::AddPhoto { photo: Box::new(conflicting) }).unwrap();
    assert_camera_groups(&c, &[vec![1, 3], vec![2], vec![4], vec![5], vec![6]]);
    c.apply(undo).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4], vec![5]]);
}

#[test]
fn collided_serial_with_no_qualified_alias_preserves_model_only_grouping() {
    let mut c = Catalog::new();
    // Duplicate counters and no nonzero fraction: no positive sequence alias
    // was available even before a known serial collision became apparent.
    for (id, name, serial) in [(1, "IMG_0100.JPG", ""), (2, "IMG_0100.jpeg", ""), (3, "IMG_0100.TIF", "one")] {
        c.apply(Op::AddPhoto { photo: Box::new(camera_lane_shot(id, name, "authored", serial, 0, false)) }).unwrap();
    }
    assert_camera_groups(&c, &[vec![1, 2], vec![3]]);
    let mut other = camera_lane_shot(4, "DSC_7777.JPG", "authored", "one", 0, false);
    other.meta.make = "Different vendor".into();
    other.meta.camera = "Different model".into();
    let undo = c.apply(Op::AddPhoto { photo: Box::new(other) }).unwrap();
    assert_camera_groups(&c, &[vec![1, 2], vec![3, 4]]);
    c.apply(undo).unwrap();
    assert_camera_groups(&c, &[vec![1, 2], vec![3]]);
}

/// All three matching counters have exactly the same normalized make (known or
/// absent). The competing row has the other make state and same known model.
fn compatible_make_fixture(candidate_make_missing: bool, competing_serial: &str) -> (Catalog, Photo) {
    let mut c = Catalog::new();
    for (id, serial, subsec) in [(1, "one", 0), (2, "", 150), (3, "one", 300)] {
        let name = format!("IMG_{:04}.JPG", 99 + id);
        let mut p = camera_lane_shot(id, &name, "authored", serial, subsec, false);
        if candidate_make_missing {
            p.meta.make.clear();
        }
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    assert_camera_groups(&c, &[vec![1, 2, 3]]);
    let mut competitor = camera_lane_shot(4, "DSC_7777.JPG", "authored", competing_serial, 200, false);
    if !candidate_make_missing {
        competitor.meta.make.clear();
    }
    (c, competitor)
}

#[test]
fn nearby_competing_body_with_compatible_missing_make_vetoes_a_positive_alias() {
    for candidate_make_missing in [false, true] {
        let (mut c, competitor) = compatible_make_fixture(candidate_make_missing, "two");
        let undo = c.apply(Op::AddPhoto { photo: Box::new(competitor) }).unwrap();
        // Either absent-make direction is ambiguous. An absent EXIF make
        // cannot establish that the nearby competitor took another model.
        assert_camera_groups(&c, &[vec![1, 3], vec![2], vec![4]]);
        c.apply(undo).unwrap();
        assert_camera_groups(&c, &[vec![1, 2, 3]]);
    }
}

#[test]
fn distant_compatible_missing_make_competitor_only_vetoes_after_a_local_edit() {
    for candidate_make_missing in [false, true] {
        let (mut c, mut competitor) = compatible_make_fixture(candidate_make_missing, "two");
        competitor.captured = Some("2026-04-03T13:00:00.200+00:00".into());
        c.apply(Op::AddPhoto { photo: Box::new(competitor) }).unwrap();
        assert_camera_groups(&c, &[vec![1, 2, 3], vec![4]]);
        let undo = c.apply(Op::SetCaptured { id: PhotoId(4), captured: Some("2026-04-03T12:00:00.200+00:00".into()) }).unwrap();
        assert_camera_groups(&c, &[vec![1, 3], vec![2], vec![4]]);
        c.apply(undo).unwrap();
        assert_camera_groups(&c, &[vec![1, 2, 3], vec![4]]);
    }
}

#[test]
fn compatible_missing_make_observation_of_the_same_body_does_not_veto() {
    for candidate_make_missing in [false, true] {
        let (mut c, same) = compatible_make_fixture(candidate_make_missing, "one");
        c.apply(Op::AddPhoto { photo: Box::new(same) }).unwrap();
        assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
    }
}

#[test]
fn compatible_missing_make_does_not_split_a_model_only_group_without_positive_counter_evidence() {
    for candidate_make_missing in [false, true] {
        let mut c = Catalog::new();
        for (id, name, serial) in [(1, "IMG_0100.JPG", ""), (2, "IMG_0100.jpeg", ""), (3, "IMG_0100.TIF", "one")] {
            let mut p = camera_lane_shot(id, name, "authored", serial, 0, false);
            if candidate_make_missing {
                p.meta.make.clear();
            }
            c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        }
        assert_camera_groups(&c, &[vec![1, 2], vec![3]]);
        let mut competitor = camera_lane_shot(4, "DSC_7777.JPG", "authored", "two", 200, false);
        if !candidate_make_missing {
            competitor.meta.make.clear();
        }
        c.apply(Op::AddPhoto { photo: Box::new(competitor) }).unwrap();
        // Duplicate counters and no fractional witness in the exact pattern
        // mean no positive alias. Compatible missing make is only a veto.
        assert_camera_groups(&c, &[vec![1, 2], vec![3], vec![4]]);
    }
}

#[test]
fn file_clock_neither_qualifies_missing_camera_alias_nor_creates_competing_body() {
    use crate::CaptureProvenance::{FileModified, RecordedMetadata};
    let mut c = intermittent_serial_catalog();
    // Same counter as a true capture, but only a filesystem date. If it enters
    // the candidate component, its duplicate counter blocks the true alias.
    let mut missing = camera_lane_shot(5, "IMG_0101.PNG", "authored", "", 200, false);
    missing.capture_provenance = FileModified;
    c.apply(Op::AddPhoto { photo: Box::new(missing) }).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4], vec![5]]);
    // An unrelated known body has a different counter pattern. Its filesystem
    // timestamp must not be treated as evidence of a nearby competing camera.
    let mut known = camera_lane_shot(6, "DSC_7777.JPG", "authored", "two", 225, false);
    known.capture_provenance = FileModified;
    let captured = known.captured.clone();
    c.apply(Op::AddPhoto { photo: Box::new(known) }).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4], vec![5], vec![6]]);
    // Real clock evidence, identified without changing the display timestamp,
    // invalidates the cached lane map; undo restores the prior qualification.
    let undo = c.apply(Op::SetCaptureProvenance { id: PhotoId(6), captured, provenance: RecordedMetadata }).unwrap();
    assert_camera_groups(&c, &[vec![1, 3], vec![2], vec![4], vec![5], vec![6]]);
    c.apply(undo).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4], vec![5], vec![6]]);
}

#[test]
fn file_clock_does_not_erase_body_model_collision_evidence() {
    let mut c = intermittent_serial_catalog();
    // A real incompatible body/model observation must still be considered
    // even when its capture clock is not suitable for proximity inference.
    let mut collision = camera_lane_shot(5, "DSC_7777.JPG", "elsewhere", "one", 225, false);
    collision.capture_provenance = crate::CaptureProvenance::FileModified;
    collision.meta.make = "Different vendor".into();
    collision.meta.camera = "Different model".into();
    let undo = c.apply(Op::AddPhoto { photo: Box::new(collision) }).unwrap();
    assert_camera_groups(&c, &[vec![1, 3], vec![2], vec![4], vec![5]]);
    c.apply(undo).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
}

#[test]
fn file_clock_never_enters_compatible_make_veto_halo() {
    use crate::CaptureProvenance::{FileModified, RecordedMetadata};
    for candidate_make_missing in [false, true] {
        let (mut c, mut competitor) = compatible_make_fixture(candidate_make_missing, "two");
        competitor.capture_provenance = FileModified;
        let captured = competitor.captured.clone();
        c.apply(Op::AddPhoto { photo: Box::new(competitor) }).unwrap();
        // In both directions the compatible-make halo ignores the untrusted
        // date. Only a real clock is evidence of a competing nearby body.
        assert_camera_groups(&c, &[vec![1, 2, 3], vec![4]]);
        let undo = c.apply(Op::SetCaptureProvenance { id: PhotoId(4), captured, provenance: RecordedMetadata }).unwrap();
        assert_camera_groups(&c, &[vec![1, 3], vec![2], vec![4]]);
        c.apply(undo).unwrap();
        assert_camera_groups(&c, &[vec![1, 2, 3], vec![4]]);
    }
}

// Actual released 46ec: a 3600.450s gap in explicit recorded instants
// appears as 450ms on the local camera clock during the autumn fold. The
// local clock remains the browsing order, but cannot tie an automatic stop
// across contradictory explicit recorded clock bases.
fn recorded_clock_photo(id: u64, folder: &str, captured: &str, bias: Option<f32>) -> Photo {
    let name = format!("IMG_{id:04}.JPG");
    let mut p = camera_lane_shot(id, &name, folder, "AUTHORED-DST-01", 0, false);
    p.captured = Some(captured.into());
    p.capture_provenance = CaptureProvenance::RecordedMetadata;
    p.meta.exposure_bias = bias;
    p
}

fn clock_catalog(offsets: [&str; 4], cross_folder: bool) -> Catalog {
    let mut c = Catalog::new();
    for (i, (ms, offset)) in [100, 200, 650, 750].into_iter().zip(offsets).enumerate() {
        let folder = if cross_folder && i >= 2 { "authored/DCIM101" } else { "authored/DCIM100" };
        let captured = format!("2026-11-01T01:30:00.{ms:03}{offset}");
        c.apply(Op::AddPhoto { photo: Box::new(recorded_clock_photo(i as u64 + 1, folder, &captured, None)) }).unwrap();
    }
    c
}

fn clock_local_order(c: &Catalog) -> Vec<PhotoId> {
    c.query(&Filter::default(), &Sort { ascending: true, ..Default::default() }).to_vec()
}

#[test]
fn recorded_dst_fold_splits_inferred_burst_without_utc_resorting_the_timeline() {
    let mut c = clock_catalog(["-07:00", "-07:00", "-08:00", "-08:00"], false);
    // This later *local* timestamp is actually earlier than the second trigger.
    let later_wall = recorded_clock_photo(5, "authored/DCIM100", "2026-11-01T01:31:00.100-07:00", None);
    c.apply(Op::AddPhoto { photo: Box::new(later_wall) }).unwrap();
    assert_eq!(clock_local_order(&c), (1..=5).map(PhotoId).collect::<Vec<_>>());
    assert_camera_groups(&c, &[vec![1, 2], vec![3, 4], vec![5]]);
    assert_eq!(frames(&c.stops()), vec![vec![1, 2], vec![3, 4], vec![5]]);
    assert_eq!(frames(&Catalog::from_snapshot(&c.to_snapshot()).unwrap().stops()), frames(&c.stops()));
}

#[test]
fn unknown_clock_basis_cannot_bridge_different_explicit_offsets_in_one_folder() {
    for offsets in [["-07:00", "", "", "-07:00"], ["", "", "", ""]] {
        let c = clock_catalog(offsets, false);
        assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
    }
    let c = clock_catalog(["-07:00", "", "", "-08:00"], false);
    // The split's exact assignment of the two unidentified photos need not
    // be guessed. No automatic component may contain both known offsets.
    let loaded = Catalog::from_snapshot(&c.to_snapshot()).unwrap();
    for cat in [&c, &loaded] {
        assert_eq!(cat.stops().photos(), 4);
        let first = cat.stop_of(PhotoId(1)).expect("first recorded endpoint remains in a stop");
        let last = cat.stop_of(PhotoId(4)).expect("last recorded endpoint remains in a stop");
        assert_ne!(first, last);
    }
    assert_eq!(frames(&c.stops()), frames(&loaded.stops()));
}

#[test]
fn cross_folder_counter_continuation_cannot_bridge_conflicting_recorded_clock_bases() {
    // Identical local timing and consecutive counters really do tie across
    // camera folders. Missing offset alone must not split this positive control.
    let control = clock_catalog(["-07:00", "", "", "-07:00"], true);
    assert_camera_groups(&control, &[vec![1, 2, 3, 4]]);
    // The conflicting offsets are at the interior of each piece, not the seam.
    // A mere last/first offset comparison at runs_on would miss the conflict.
    let disputed = clock_catalog(["-07:00", "", "", "-08:00"], true);
    assert_camera_groups(&disputed, &[vec![1, 2], vec![3, 4]]);
}

fn recorded_bracket_clock_catalog(offset: &str) -> Catalog {
    let mut c = Catalog::new();
    // The five biases are even when sorted, but the last three alone are
    // not: [-1, 1, 2] has 2EV and 1EV steps. A new same-basis B bracket
    // cannot independently justify the distant fifth frame after a split.
    for (i, (local, bias)) in [("00.100", -2.), ("00.200", 0.), ("00.650", -1.), ("00.750", 2.), ("20.000", 1.)].into_iter().enumerate() {
        let offset = if i < 2 { "-07:00" } else { offset };
        let captured = format!("2026-11-01T01:30:{local}{offset}");
        c.apply(Op::AddPhoto { photo: Box::new(recorded_clock_photo(i as u64 + 1, "authored/DCIM100", &captured, Some(bias))) }).unwrap();
    }
    c
}

#[test]
fn bracket_lookahead_cannot_leak_pace_past_recorded_clock_barrier() {
    use lightcraft_cull::stops::Why;
    // A five-frame bracket spanning a slow gap is legitimate on one clock.
    let control = recorded_bracket_clock_catalog("-07:00");
    assert_camera_groups(&control, &[vec![1, 2, 3, 4, 5]]);
    assert_eq!(control.stops().why(0), Why::Bracket);
    // The two known clock bases cannot form a single bracket. In particular,
    // after a cut before frame 3 the invalid five-frame bracket must not
    // leave a stale bracket_until joining frame 5's otherwise too-long pause.
    let disputed = recorded_bracket_clock_catalog("-08:00");
    assert_camera_groups(&disputed, &[vec![1, 2], vec![3, 4], vec![5]]);
    let stops = disputed.stops();
    assert_eq!(stops.why(0), Why::Burst);
    assert_eq!(stops.why(1), Why::Burst);
    assert_eq!(stops.why(2), Why::Single);
}

#[test]
fn offset_only_catalog_edit_recomputes_the_partition_like_fresh_load_and_undo() {
    let mut c = clock_catalog(["-07:00"; 4], false);
    assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
    let before = c.stops_generation();
    let prior_order = clock_local_order(&c);
    let op = |id, time: &str| Op::capture_with_provenance(PhotoId(id), Some(time.into()), CaptureProvenance::RecordedMetadata);
    let undo = c.apply(Op::Batch { ops: vec![op(3, "2026-11-01T01:30:00.650-08:00"), op(4, "2026-11-01T01:30:00.750-08:00")] }).unwrap();
    assert_eq!(clock_local_order(&c), prior_order);
    assert_camera_groups(&c, &[vec![1, 2], vec![3, 4]]);
    assert!(c.stops_generation() > before);
    c.apply(undo).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
    assert_eq!(clock_local_order(&c), prior_order);
}

#[test]
fn explicit_stop_join_across_a_recorded_clock_disagreement_remains_user_authority() {
    let mut c = clock_catalog(["-07:00", "-07:00", "-08:00", "-08:00"], false);
    // Set before asking for any derived partition so this remains a manual
    // positive control both before and after fresh-grouping safety changes.
    c.apply(Op::SetStopHint { id: PhotoId(3), hint: StopHint::Join }).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
    assert_eq!(clock_local_order(&c), (1..=4).map(PhotoId).collect::<Vec<_>>());
}

#[test]
fn recorded_capture_offsets_require_complete_valid_explicit_metadata() {
    let cases = [
        ("2026-11-01T01:30:00.000-07:00", Some(-7 * 3600)),
        ("2026-11-01T01:30:00-08:00", Some(-8 * 3600)),
        ("2024-02-29T23:59:59.1234567+05:30", Some(19800)),
        ("2026-11-01T01:30:00Z", Some(0)),
        ("2026-11-01T01:30:00+00:00", Some(0)),
        ("2026-11-01T01:30:00-00:00", None),
        ("2026-11-01T01:30:00", None),
        ("2026-11-01T01:30:00.750", None),
        ("2026-11-01T01:30-07:00", None),
        ("2026-02-30T01:30:00-08:00", None),
        ("2026-11-01T24:30:00-08:00", None),
        ("2026-11-01T01:30:60-08:00", None),
        ("2026-11-01T01:30:00-24:00", None),
        ("2026-11-01T01:30:00+01:60", None),
        ("2026-11-01T01:30:00.-07:00", None),
        ("2026-11-01T01:30:00-0700", None),
    ];
    for (captured, expected) in cases {
        let p = recorded_clock_photo(1, "authored", captured, None);
        assert_eq!(p.recorded_capture_offset_seconds(), expected, "{captured}");
        assert_eq!(scalar_recorded_offset(&p), expected, "independent oracle: {captured}");
    }
    for provenance in [CaptureProvenance::Unknown, CaptureProvenance::FileModified, CaptureProvenance::UserDeclared] {
        let mut p = recorded_clock_photo(1, "authored", "2026-11-01T01:30:00.750-08:00", None);
        p.capture_provenance = provenance;
        assert_eq!(p.recorded_capture_offset_seconds(), None);
        assert_eq!(scalar_recorded_offset(&p), None);
    }
}

#[test]
fn missing_to_explicit_clock_updates_incrementally_and_can_be_undone() {
    let mut c = clock_catalog(["-07:00", "", "", ""], false);
    assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
    let before = c.stops_generation();
    let prior_order = clock_local_order(&c);
    let undo =
        c.apply(Op::capture_with_provenance(PhotoId(4), Some("2026-11-01T01:30:00.750-08:00".into()), CaptureProvenance::RecordedMetadata)).unwrap();
    let loaded = Catalog::from_snapshot(&c.to_snapshot()).unwrap();
    for cat in [&c, &loaded] {
        assert_eq!(cat.stops().photos(), 4);
        let first = cat.stop_of(PhotoId(1)).unwrap();
        let last = cat.stop_of(PhotoId(4)).unwrap();
        assert_ne!(first, last);
    }
    assert_eq!(frames(&c.stops()), frames(&loaded.stops()));
    assert!(c.stops_generation() > before);
    assert_eq!(clock_local_order(&c), prior_order);
    c.apply(undo).unwrap();
    assert_camera_groups(&c, &[vec![1, 2, 3, 4]]);
    assert_eq!(clock_local_order(&c), prior_order);
}
