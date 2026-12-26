//! What a photographer's whole archive costs: twenty years of raws and JPEGs, a third or more of
//! them shot in bursts, opened, searched, sorted, culled and saved.
//!
//! ```text
//! cargo run --release -p lightcraft-catalog --example archive_bench -- <new scratch dir> [photos=1000000] [own-wb] [queries]
//! archive_bench <unused new path> [photos=1000000] mutations
//! archive_bench <unused new path> [photos=1000000] cold-queries
//! archive_bench <unused new path> [photos=1000000] pair-heavy
//! archive_bench <scratch dir> open
//! archive_bench <new scratch dir> legacy-create [photos=1000000]
//! archive_bench <scratch dir> legacy-upgrade
//! ```
//!
//! The full benchmark creates a new scratch directory and removes it on completion; it refuses an existing directory.
//! `queries`, `mutations`, `cold-queries` and `pair-heavy` leave out saving and opening and do not touch the named directory. Prints one
//! `bench <name> <wall ms> <thread ms>` line per measurement and
//! `mem <name> <MB>` lines (Linux: resident set), so a script can compare runs. The library is opened
//! in a program of its own (this one again, with `open` for the photos), which says how much memory that took
//! at most. On platforms without the Linux thread-time counter, the two times are both wall time.
//! `own-wb`: every raw press has the white balance the camera measured, not one for all.

use std::io::Write;
use std::sync::Arc;
use std::time::Instant;

use lightcraft_catalog::tally::AlbumTally;
use lightcraft_catalog::{
    Album, AlbumId, Catalog, Filter, Flag, FsStore, GroupBy, HistoryStep, Journal, LibrarySettings, Listing, MediaKind, Op, Photo, PhotoId, Sort,
    SortKey, Source, StopHint,
};
use lightcraft_develop::DevelopSettings;

type Res<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

/// Resident memory in MB (Linux only): now (`VmRSS`) or at most so far (`VmHWM`).
fn memory_mb(which: &str) -> Option<f64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = s.lines().find(|l| l.starts_with(which))?;
    line.split_whitespace().nth(1)?.parse::<f64>().ok().map(|kb| kb / 1024.0)
}

fn mem(what: &str) {
    if let Some(mb) = memory_mb("VmRSS:") {
        println!("mem {what} {mb:.0}");
    }
}

/// A small, repeatable random source.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(1);
        lightcraft_catalog::mix64(self.0)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// (camera, lenses, raw extension or JPEG, width, height, frames per second)
const BODIES: &[(&str, &str, &str, u32, u32, u64)] = &[
    ("Canon EOS 20D", "EF17-85mm f/4-5.6 IS USM", "CR2", 3504, 2336, 5),
    ("Canon EOS 5D Mark II", "EF24-70mm f/2.8L USM", "CR2", 5616, 3744, 4),
    ("NIKON CORPORATION NIKON D750", "70.0-200.0 mm f/2.8", "NEF", 6016, 4016, 6),
    ("SONY ILCE-7RM4", "FE 85mm F1.4 GM", "ARW", 9504, 6336, 10),
    ("SONY ILCE-1", "FE 200-600mm F5.6-6.3 G OSS", "ARW", 8640, 5760, 30),
    ("Apple iPhone 14 Pro", "iPhone 14 Pro back triple camera 6.86mm f/1.78", "JPEG", 4032, 3024, 1),
];

/// The archive's photos: shoots on some days of twenty years, in capture order.
fn archive(n: u64, own_wb: bool) -> Vec<Photo> {
    let mut r = Rng(42);
    let mut out = Vec::with_capacity(n as usize);
    let mut day = 0i64;
    let start = 1_104_537_600i64; // 2005-01-01
    while (out.len() as u64) < n {
        day += 1 + r.below(3) as i64;
        let era = ((day as usize) * BODIES.len() / 7300).min(BODIES.len() - 1);
        let body = &BODIES[if r.below(5) == 0 { BODIES.len() - 1 } else { era }];
        let mut at = (start + (day % 7300) * 86_400 + 8 * 3600) * 1000;
        let shots = 20 + r.below(700);
        let mut s = 0;
        while s < shots && (out.len() as u64) < n {
            // a third of the presses are bursts
            let burst = if r.below(3) == 0 { 3 + r.below(18) } else { 1 };
            at += 2_000 + r.below(90_000) as i64;
            let wb = if own_wb { (3000.0 + r.below(4000) as f64, r.below(200) as f64 / 10.0) } else { (5200.0, 3.0) };
            for f in 0..burst {
                if out.len() as u64 >= n {
                    break;
                }
                let i = out.len() as u64;
                let t = at + f as i64 * 1000 / body.5.max(1) as i64;
                let iso = lightcraft_catalog::dates::civil(t.div_euclid(1000));
                let captured = format!("{iso}.{:03}", t.rem_euclid(1000));
                let raw = body.2 != "JPEG";
                let ext = if raw { body.2 } else { "JPG" };
                let name = format!("IMG_{:04}.{ext}", i % 10_000);
                let path = format!("/Volumes/Archive/Photos/{}/{}/{name}", &iso[..4], &iso[..10]);
                let mut p = Photo::new(PhotoId(i + 1), Source::File { path }, &name, body.2, body.3, body.4, "2026-01-01T00:00:00");
                p.kind = if raw { MediaKind::Raw } else { MediaKind::Image };
                p.file_size = if raw { 25_000_000 } else { 4_000_000 } + r.below(9_000_000);
                p.captured = Some(captured);
                p.content_hash = Some(format!("{:032x}", lightcraft_catalog::mix64(i)));
                p.meta.camera = body.0.into();
                p.meta.lens = body.1.into();
                p.meta.focal_mm = Some(35.0 + r.below(60) as f32);
                p.meta.aperture = Some(2.8);
                p.meta.shutter = "1/250".into();
                p.meta.exposure_time = Some(0.004);
                p.meta.iso = Some(100 << r.below(6));
                p.meta.serial_number = format!("0{}", era * 1_234_567);
                if raw {
                    p.as_shot_wb = Some(wb);
                    p.develop = Arc::new(p.import_defaults());
                }
                if r.below(4) == 0 {
                    p.meta.keywords = vec![format!("subject {}", r.below(800)), "places|italy|rome".into()];
                }
                if r.below(3) == 0 {
                    p.meta.gps = Some((41.0 + r.below(100_000) as f64 * 1e-5, 12.0 + r.below(100_000) as f64 * 1e-5));
                }
                p.rating = if r.below(12) == 0 { 1 + r.below(5) as u8 } else { 0 };
                p.flag = match r.below(20) {
                    0 => Flag::Pick,
                    1..=5 => Flag::Reject,
                    _ => Flag::None,
                };
                out.push(p);
                s += 1;
            }
        }
    }
    out
}

/// A preset for one photo: its settings, a little brighter, and the History step.
fn brighter(p: &Photo) -> [Op; 2] {
    let mut settings = DevelopSettings::clone(&p.develop);
    settings.light.exposure = 0.35;
    let (settings, label) = (Arc::new(settings), "Brighter".to_string());
    let step = HistoryStep { label: label.clone(), settings: settings.clone(), start: false };
    [Op::SetDevelop { id: p.id, settings, label, edited: None }, Op::PushHistory { id: p.id, step }]
}

/// The time since `t`, and of that the time this thread ran (Linux), which other programs on the machine don't add to.
struct Watch(Instant, Option<f64>);

impl Watch {
    fn start() -> Watch {
        Watch(Instant::now(), Watch::ran())
    }

    /// How long this thread has run, in ms.
    fn ran() -> Option<f64> {
        let s = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
        s.split_whitespace().next()?.parse::<f64>().ok().map(|ns| ns / 1e6)
    }

    fn stop(self) -> (f64, f64) {
        let ran = Watch::ran().zip(self.1).map(|(now, then)| now - then);
        let all = ms(self.0);
        (all, ran.unwrap_or(all))
    }
}

/// Best of three.
fn time<T>(what: &str, mut f: impl FnMut() -> T) -> T {
    let t = Watch::start();
    let mut last = f();
    let mut best = t.stop();
    if best.0 < 4_000.0 {
        for _ in 0..2 {
            let t = Watch::start();
            last = f();
            let now = t.stop();
            best = (best.0.min(now.0), best.1.min(now.1));
        }
    }
    println!("bench {what} {:.2} {:.2}", best.0, best.1);
    last
}

fn once<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let t = Watch::start();
    let r = f();
    let (all, ran) = t.stop();
    println!("bench {what} {all:.2} {ran:.2}");
    r
}

/// The bytes of everything in `dir`.
fn on_disk(dir: &std::path::Path) -> std::io::Result<u64> {
    std::fs::read_dir(dir)?.try_fold(0, |sum, e| {
        let e = e?;
        Ok(sum + if e.file_type()?.is_dir() { on_disk(&e.path())? } else { e.metadata()?.len() })
    })
}

/// Open the library as a program that has just started, and say what that took.
fn open_alone(dir: &std::path::Path) -> Res<()> {
    let store = FsStore::open(dir)?;
    let (_, cat, _) = once("open_alone", || Journal::open(Box::new(store)))?;
    mem("open_alone");
    if let Some(mb) = memory_mb("VmHWM:") {
        println!("mem open_alone_peak {mb:.0}");
    }
    // (as a program that ends: taking a million photos apart is no part of this)
    std::mem::forget(cat);
    Ok(())
}

/// A preset is given to every photo of the library, saved, and the library opened again.
fn edit_every_photo(mut cat: Catalog, mut j: Journal, dir: &std::path::Path) -> Res<()> {
    let edit = Op::Batch { ops: cat.photos().flat_map(|p| brighter(p)).collect() };
    let logged = edit.clone();
    once("edit_all_apply", || cat.apply_new(edit))?;
    once("edit_all_append", || j.append(&[logged]))?;
    mem("edited_all");
    once("edit_all_snapshot_blocking", || j.snapshot_in_background(&cat))?;
    once("edit_all_snapshot_total", || j.wait())?;
    println!("size edit_all_on_disk_bytes_per_photo {:.0}", on_disk(dir)? as f64 / cat.len() as f64);
    drop(j);
    let store = FsStore::open(dir)?;
    let (_, back, _) = once("edit_all_open", || Journal::open(Box::new(store)))?;
    assert!(back.photos().eq(cat.photos()), "every edit is there");
    Ok(())
}

/// A synthetic v30 inline fixture using only the benchmark's upstream-era fields. This is not a
/// library written by a LightCraft executable. Create it separately from the timed child so that
/// peak memory in the upgrade measures opening, not fixture generation.
fn legacy_create(dir: &std::path::Path, n: u64) -> Res<()> {
    // Refuse to overwrite an existing directory, even if the caller supplied the wrong one.
    std::fs::create_dir(dir)?;
    let mut cat = Catalog::new();
    for p in archive(n, true) {
        cat.apply(Op::AddPhoto { photo: Box::new(p) })?;
    }
    let file = std::fs::File::create(dir.join("catalog.snap"))?;
    let mut writer = std::io::BufWriter::new(file);
    write!(writer, "{{\"format\":\"lightcraft-catalog\",\"version\":{},\"seq\":0,\"catalog\":", lightcraft_catalog::journal::LIGHTCRAFT_VERSION)?;
    serde_json::to_writer(&mut writer, &cat)?;
    writeln!(writer, "}}")?;
    writer.flush()?;
    std::fs::write(dir.join("benchmark-synthetic-v30"), n.to_string())?;
    println!("legacy fixture {n} photos (synthetic version 30 inline)");
    Ok(())
}

/// Open the synthetic v30 fixture in a fresh process and time the actual upgrade. The old snapshot
/// must have been retained and the upgraded manifest must have landed before claiming success.
fn legacy_upgrade(dir: &std::path::Path) -> Res<()> {
    let expected: usize = std::fs::read_to_string(dir.join("benchmark-synthetic-v30"))?.parse()?;
    let store = FsStore::open(dir)?;
    let (journal, cat, report) = once("legacy_upgrade", || Journal::open(Box::new(store)))?;
    if report.upgraded_from != Some(lightcraft_catalog::journal::LIGHTCRAFT_VERSION) || report.kept.is_empty() || cat.len() != expected {
        return Err("expected a synthetic legacy fixture that was actually upgraded".into());
    }
    println!("legacy upgraded photos {}", cat.len());
    println!("size upgraded_snapshot_bytes_per_photo {:.0}", journal.snapshot_bytes() as f64 / cat.len().max(1) as f64);
    mem("legacy_upgrade");
    if let Some(mb) = memory_mb("VmHWM:") {
        println!("mem legacy_upgrade_peak {mb:.0}");
    }
    Ok(())
}

fn main() -> Res<()> {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().ok_or("usage: archive_bench <new scratch dir> [photos] [own-wb] [queries]")?);
    let photos = args.next();
    match photos.as_deref() {
        Some("open") => return open_alone(&dir),
        Some("legacy-create") => return legacy_create(&dir, args.next().map_or(Ok(1_000_000), |a| a.parse())?),
        Some("legacy-upgrade") => return legacy_upgrade(&dir),
        _ => {}
    }
    let n: u64 = photos.map_or(Ok(1_000_000), |a| a.parse())?;
    let mut own_wb = false;
    let mut only_queries = false;
    let mut mutation_breakdown = false;
    let mut cold = false;
    let mut pair_heavy = false;
    for mode in args {
        match mode.as_str() {
            "own-wb" => own_wb = true,
            "queries" => only_queries = true,
            "mutations" => mutation_breakdown = true,
            "cold-queries" => cold = true,
            "pair-heavy" => pair_heavy = true,
            _ => return Err(format!("unknown benchmark mode: {mode}").into()),
        }
    }
    if n == 0 {
        return Err("the benchmark requires at least one photo".into());
    }
    if pair_heavy {
        if only_queries || mutation_breakdown || cold || own_wb || n > 1_000_000 || !n.is_multiple_of(20) || dir.exists() {
            return Err("pair-heavy requires an unused path and a positive multiple of 20 photos up to 1000000, with no other mode".into());
        }
        return pair_heavy_bench(n);
    }
    if cold {
        if only_queries || mutation_breakdown || n > 1_000_000 || dir.exists() {
            return Err("cold-queries requires an unused path, 1..=1000000 photos and no other benchmark mode".into());
        }
        return cold_queries(&generated(n, own_wb)?);
    }
    if mutation_breakdown {
        if only_queries || n > 1_000_000 || dir.exists() {
            return Err("mutations requires an unused path, 1..=1000000 photos and no queries mode".into());
        }
        let mut cat = generated(n, own_wb)?;
        return mutations(&mut cat);
    }
    if only_queries {
        let mut cat = generated(n, own_wb)?;
        return queries(&mut cat, n);
    }

    // All subsequent writes are confined to a new disposable directory.
    std::fs::create_dir(&dir)?;
    mem("start");
    {
        let cat = generated(n, own_wb)?;
        let (mut j, _, _) = Journal::open(Box::new(FsStore::open(&dir)?))?;
        once("snapshot_first", || j.snapshot(&cat))?;
        println!("size snapshot_bytes_per_photo {:.0}", j.snapshot_bytes() as f64 / n as f64);
        mem("after_snapshot");
    }
    mem("dropped");
    println!("size on_disk_bytes_per_photo {:.0}", on_disk(&dir)? as f64 / n as f64);
    let alone = std::process::Command::new(std::env::current_exe()?).arg(&dir).arg("open").status()?;
    if !alone.success() {
        return Err("the library doesn't open".into());
    }
    let store = FsStore::open(&dir)?;
    let (mut j, mut cat, _) = once("open", || Journal::open(Box::new(store)))?;
    mem("opened");
    assert_eq!(cat.len() as u64, n);

    // Keep query-only edits out of the storage workload; every subsequent edit on the saved
    // catalog is also journaled, so the storage timings describe a valid library state.
    let mut query_cat = cat.clone();
    queries(&mut query_cat, n)?;
    drop(query_cat);
    let view = cat.query(&Filter::default(), &Sort::default());
    let lead = mid(&view)?;
    let pick = Op::SetFlag { id: lead, flag: Flag::Pick };
    cat.apply(pick.clone())?;
    time("append_one_fsync", || -> Res<()> {
        j.append(std::slice::from_ref(&pick))?;
        Ok(())
    })?;
    once("snapshot_background_blocking", || j.snapshot_in_background(&cat))?;
    once("snapshot_background_total", || j.wait())?;

    // A shoot is culled, one photo at a time, and the library saved.
    let shoot: Vec<PhotoId> = view.iter().skip(n as usize / 4).take(300).copied().collect();
    for id in shoot {
        let op = Op::SetFlag { id, flag: Flag::Reject };
        cat.apply(op.clone())?;
        j.append(&[op])?;
    }
    once("snapshot_cull_300_blocking", || j.snapshot_in_background(&cat))?;
    once("snapshot_cull_300_total", || j.wait())?;
    println!("size on_disk_after_bytes_per_photo {:.0}", on_disk(&dir)? as f64 / n as f64);
    let points = Journal::points(&mut FsStore::open(&dir)?)?;
    let oldest = points.last().ok_or("no earlier state is kept")?;
    let mut store = FsStore::open(&dir)?;
    let then = once("open_point", || Journal::open_point(&mut store, &oldest.name, &Default::default()))?;
    println!("size points {} photos {}", points.len(), then.len());
    drop(then);

    edit_every_photo(cat, j, &dir)?;
    mem("end");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

fn generated(n: u64, own_wb: bool) -> Res<Catalog> {
    let photos = once("generate", || archive(n, own_wb));
    let mut cat = Catalog::new();
    once("add_all", || -> Res<()> {
        for p in photos {
            cat.apply(Op::AddPhoto { photo: Box::new(p) })?;
        }
        Ok(())
    })?;
    mem("built");
    Ok(cat)
}

/// Disentangle mutation of the live catalog from a held immutable worker
/// snapshot, list patching, and whole query. Every timed edit actually changes
/// a flag; no journaling, originals, or per-photo cryptographic work is done.
/// Only one snapshot is held at a time and no more than 300 edits are batched.
fn mutations(cat: &mut Catalog) -> Res<()> {
    let all = Filter::default();
    let picks = Filter { flag: Some(Flag::Pick), ..Filter::default() };
    let sort = Sort::default();
    let mut all_list = once("mutation_all_listing_cold", || Listing::of(cat, all.clone(), sort, false));
    let selected = mid(all_list.photos())?;
    // Known initial value so every operation timed below changes actual state.
    cat.apply(Op::SetFlag { id: selected, flag: Flag::None })?;
    all_list.refresh(cat, None);
    let mut pick_list = once("mutation_pick_listing_cold", || Listing::of(cat, picks.clone(), sort, false));
    mem("mutation_warm");

    once("mutation_apply_unshared", || cat.apply(Op::SetFlag { id: selected, flag: Flag::Pick }))?;
    once("mutation_patch_unaffected_order", || all_list.refresh(cat, None));
    once("mutation_patch_pick_insert", || pick_list.refresh(cat, None));
    assert!(pick_list.photos().contains(&selected));

    // No competing worker required to measure the worst case: keep the immutable
    // snapshot alive across two edits. First write may copy the map, the second
    // must not pay that cost again merely because the old worker is still alive.
    let snapshot = once("mutation_snapshot_clone", || cat.clone());
    mem("mutation_snapshot_held");
    once("mutation_apply_first_with_snapshot", || cat.apply(Op::SetFlag { id: selected, flag: Flag::None }))?;
    mem("mutation_first_write_with_snapshot");
    assert_eq!(snapshot.photo(selected).ok_or("snapshot missing fixture")?.flag, Flag::Pick);
    once("mutation_patch_pick_remove_while_snapshot_held", || pick_list.refresh(cat, None));
    once("mutation_apply_second_with_same_snapshot", || cat.apply(Op::SetFlag { id: selected, flag: Flag::Reject }))?;
    assert_eq!(snapshot.photo(selected).ok_or("snapshot missing fixture")?.flag, Flag::Pick);
    once("mutation_drop_snapshot", || drop(snapshot));
    mem("mutation_snapshot_released");
    all_list.refresh(cat, None);
    pick_list.refresh(cat, None);

    let edits = |n: usize, cat: &Catalog| {
        all_list
            .photos()
            .iter()
            .take(n)
            .filter_map(|id| {
                let old = cat.photo(*id)?.flag;
                Some(Op::SetFlag { id: *id, flag: if old == Flag::Pick { Flag::Reject } else { Flag::Pick } })
            })
            .collect::<Vec<_>>()
    };
    for n in [20, 300] {
        let ops = edits(n, cat);
        if ops.is_empty() {
            continue;
        }
        let count = ops.len();
        let snapshot = once(&format!("mutation_batch_{count}_snapshot_clone"), || cat.clone());
        once(&format!("mutation_batch_{count}_with_snapshot_apply"), || cat.apply(Op::Batch { ops }))?;
        once(&format!("mutation_batch_{count}_snapshot_drop"), || drop(snapshot));
        once(&format!("mutation_batch_{count}_pick_patch"), || pick_list.refresh(cat, None));
    }
    // Re-query a warmed live catalog and an independently cloned worker catalog
    // separately; these are query CPU timings, not worker scheduling latency.
    once("mutation_pick_whole_live_query", || cat.query(&picks, &sort));
    let snapshot = once("mutation_worker_snapshot_clone", || cat.clone());
    once("mutation_pick_whole_snapshot_query", || snapshot.query(&picks, &sort));
    once("mutation_worker_snapshot_drop", || drop(snapshot));
    assert_eq!(pick_list.photos().as_slice(), cat.query(&picks, &sort));

    // A warm photo map is shared, but the Catalog still owns album member
    // vectors by value. A large regular album exposes that separate clone cost.
    let album_id = cat.alloc_album_id();
    let photos = all_list.photos().as_ref().clone();
    println!("size mutation_large_album_members {}", photos.len());
    once("mutation_large_album_setup", || cat.apply(Op::AddAlbum { album: Album { photos, ..Album::new(album_id, "Synthetic benchmark album") } }))?;
    let snapshot = once("mutation_snapshot_clone_with_large_album", || cat.clone());
    let old = cat.photo(selected).ok_or("live fixture missing")?.flag;
    let next = if old == Flag::Pick { Flag::None } else { Flag::Pick };
    once("mutation_apply_with_large_album_snapshot", || cat.apply(Op::SetFlag { id: selected, flag: next }))?;
    assert_eq!(snapshot.photo(selected).ok_or("snapshot missing fixture")?.flag, old);
    once("mutation_large_album_snapshot_drop", || drop(snapshot));
    mem("mutation_end");
    Ok(())
}

/// Six known RAW+JPEG pairs per twenty files (30% companions), plus same-stem
/// negative controls. All paths are wholly synthetic; no file is read or written.
/// Two files of one group may be a valid pair only when their metadata agrees.
fn paired_fixture(n: u64) -> Res<Catalog> {
    let mut cat = Catalog::new();
    once("pair_fixture_generate_and_add", || -> Res<()> {
        for group in 0..n / 20 {
            for slot in 0..20 {
                let id = PhotoId(group * 20 + slot + 1);
                let exposure = if slot < 16 {
                    slot / 2
                } else if slot < 19 {
                    8
                } else {
                    9
                };
                let raw = if slot < 16 { slot % 2 == 0 } else { slot < 18 };
                let stem = format!("IMG_{:06}", group * 10 + exposure);
                let stem = if slot % 2 == 1 { stem.to_lowercase() } else { stem };
                let ext = if raw && slot == 17 {
                    "DNG"
                } else if raw {
                    "NEF"
                } else {
                    "JPG"
                };
                let name = format!("{stem}.{ext}");
                let shot = 1_704_067_200 + (group as i64 / 30) * 86_400 + 8 * 3600 + (group as i64 % 30) * 90 + exposure as i64 * 2;
                let captured = lightcraft_catalog::dates::civil(shot + i64::from(slot == 13 && group % 2 == 0) * 10);
                let date = lightcraft_catalog::dates::civil(shot);
                let separate_folder = slot == 15 && group % 2 == 1;
                let folder = if separate_folder { "Different card" } else { "Camera originals" };
                let path = format!("/Synthetic/{folder}/{}/{name}", &date[..10]);
                let cropped = slot == 15 && group % 2 == 0;
                let (width, height) = if cropped {
                    (4000, 4000)
                } else if raw {
                    (6000, 4000)
                } else {
                    (3000, 2000)
                };
                let mut p = Photo::new(id, Source::File { path }, &name, if raw { ext } else { "JPEG" }, width, height, "2026-01-01T00:00:00");
                p.kind = if raw { MediaKind::Raw } else { MediaKind::Image };
                p.captured = Some(captured);
                let other_camera = slot == 13 && group % 2 == 1;
                p.meta.camera = if other_camera { "Nikon Z6 II" } else { "Nikon Z6 III" }.into();
                p.meta.serial_number = if other_camera { "1234568" } else { "1234567" }.into();
                p.meta.lens = "NIKKOR Z 40mm f/2".into();
                p.meta.focal_mm = Some(40.0);
                p.meta.aperture = Some(2.8);
                p.meta.shutter = "1/250".into();
                p.meta.exposure_time = Some(0.004);
                p.meta.iso = Some(100 << (group % 6));
                p.file_size = if raw { 28_000_000 } else { 5_200_000 };
                cat.apply(Op::AddPhoto { photo: Box::new(p) })?;
            }
        }
        Ok(())
    })?;
    mem("pair_fixture_built");
    Ok(cat)
}

fn verify_pair_fixture(cat: &Catalog) -> usize {
    let mut found = 0usize;
    for p in cat.photos() {
        let slot = (p.id.0 - 1) % 20;
        let want = (slot < 12 && slot % 2 == 1).then(|| PhotoId(p.id.0 - 1));
        assert_eq!(cat.companion_of(p.id), want, "wrong companion relation for {:?}", p.id);
        if want.is_some() {
            found += 1;
        }
        if slot < 12 && slot % 2 == 0 {
            assert_eq!(cat.companions(p.id), &[PhotoId(p.id.0 + 1)]);
        } else {
            assert!(cat.companions(p.id).is_empty());
        }
    }
    found
}

fn pair_heavy_bench(n: u64) -> Res<()> {
    let mut cat = paired_fixture(n)?;
    let n = n as usize;
    let expected = n / 20 * 6;
    let shown = n - expected;
    let all = Filter::default();
    let both = Filter { text: "has:raw has:jpeg".into(), ..Default::default() };
    let sort = Sort::default();
    let pairs = |pairs| Op::SetLibrarySettings { settings: LibrarySettings { pairs, ..Default::default() } };
    assert_eq!(cat.len(), n);
    assert!(!cat.settings().pairs);
    // A separate initially cold catalog shares the photos, never the newly built
    // columns. Measure cold pairing before warm enablement, with no fixture repeat.
    let mut cold = cat.clone();
    cold.apply(pairs(true))?;
    assert_eq!(once("pair_cold_paired_count", || cold.count(&all)), shown);
    drop(cold);
    assert_eq!(once("pair_cold_unpaired_count", || cat.count(&all)), n);
    assert_eq!(time("pair_warm_unpaired_count", || cat.count(&all)), n);
    once("pair_warm_enable", || cat.apply(pairs(true)))?;
    mem("pair_enabled");
    assert_eq!(time("pair_warm_paired_count", || cat.count(&all)), shown);
    assert_eq!(time("pair_library_counts", || cat.library_counts()).total, shown);
    let all_list = once("pair_all_listing_cold", || Listing::of(&cat, all.clone(), sort, false));
    assert_eq!(all_list.photos().len(), shown);
    assert_eq!(time("pair_all_query_warm", || cat.query(&all, &sort)), **all_list.photos());
    assert_eq!(time("pair_has_raw_and_jpeg_query", || cat.query(&both, &sort)).len(), expected);
    assert_eq!(time("pair_has_raw_and_jpeg_count", || cat.count(&both)), expected);
    let found = once("pair_verify_every_relationship", || verify_pair_fixture(&cat));
    assert_eq!(found, expected);
    assert!(all_list.photos().iter().all(|id| cat.companion_of(*id).is_none()));
    println!("size actual_pairs {found}");
    println!("size standalone_files {}", n - found * 2);
    println!("size shown_exposures {shown}");
    assert!(cat.pairs_that_differ().is_empty());
    pair_heavy_edits(&mut cat, n, shown, all_list)?;
    once("pair_warm_disable", || cat.apply(pairs(false)))?;
    assert_eq!(cat.count(&all), n);
    assert_eq!(cat.companion_of(PhotoId(2)), None);
    mem("pair_end");
    Ok(())
}

fn pair_heavy_edits(cat: &mut Catalog, n: usize, shown: usize, mut all_list: Listing) -> Res<()> {
    let all = Filter::default();
    let picks = Filter { flag: Some(Flag::Pick), ..Default::default() };
    let sort = Sort::default();
    let mut pick_list = once("pair_pick_listing_cold", || Listing::of(cat, picks.clone(), sort, false));
    assert!(pick_list.photos().is_empty());
    let raw = PhotoId((n as u64 / 40) * 20 + 1);
    let jpg = PhotoId(raw.0 + 1);
    let pick_pair = Op::Batch { ops: [raw, jpg].map(|id| Op::SetFlag { id, flag: Flag::Pick }).into() };
    let undo = once("pair_flag_two_files_apply", || cat.apply(pick_pair))?;
    once("pair_flag_all_list_patch", || all_list.refresh(cat, None));
    once("pair_flag_pick_list_patch", || pick_list.refresh(cat, None));
    assert_eq!(pick_list.photos().as_slice(), &[raw]);
    assert_eq!(cat.library_counts().picks, 1);
    assert!(cat.pairs_that_differ().is_empty());
    once("pair_flag_undo", || cat.apply(undo))?;
    pick_list.refresh(cat, None);
    all_list.refresh(cat, None);
    assert!(pick_list.photos().is_empty());
    assert_eq!(cat.library_counts().picks, 0);

    // Real pair-aware batches explicitly apply both files; the catalog does not
    // invent decisions for companion IDs. Hold a worker snapshot to expose COW.
    let ids: Vec<_> = (0..n as u64 / 20).flat_map(|g| (0..6).map(move |i| PhotoId(g * 20 + i * 2 + 1))).take(150).collect();
    let ops: Vec<_> = ids.iter().flat_map(|id| [*id, PhotoId(id.0 + 1)]).map(|id| Op::SetFlag { id, flag: Flag::Pick }).collect();
    let files = ops.len();
    let snapshot = cat.clone();
    let undo = once(&format!("pair_batch_{files}_files_apply_with_snapshot"), || cat.apply(Op::Batch { ops }))?;
    assert_eq!(snapshot.library_counts().picks, 0);
    once(&format!("pair_batch_{files}_snapshot_drop"), || drop(snapshot));
    once(&format!("pair_batch_{files}_all_list_patch"), || all_list.refresh(cat, None));
    once(&format!("pair_batch_{files}_pick_list_patch"), || pick_list.refresh(cat, None));
    assert_eq!(pick_list.photos().len(), ids.len());
    assert_eq!(cat.library_counts().picks, ids.len());
    assert_eq!(pick_list.photos().as_slice(), cat.query(&picks, &sort));
    assert!(cat.pairs_that_differ().is_empty());
    once("pair_batch_undo", || cat.apply(undo))?;
    pick_list.refresh(cat, None);
    all_list.refresh(cat, None);
    assert!(pick_list.photos().is_empty());

    let split =
        Op::SetFile { id: raw, source: Source::File { path: "/Synthetic/Renamed/standalone.NEF".into() }, file_name: "standalone.NEF".into() };
    let undo = once("pair_split_by_rename_apply", || cat.apply(split))?;
    once("pair_split_listing_patch", || all_list.refresh(cat, None));
    assert_eq!(cat.companion_of(jpg), None);
    assert_eq!(all_list.photos().len(), shown + 1);
    assert_eq!(all_list.photos().as_slice(), cat.query(&all, &sort));
    once("pair_rejoin_undo_apply", || cat.apply(undo))?;
    once("pair_rejoin_listing_patch", || all_list.refresh(cat, None));
    assert_eq!(cat.companion_of(jpg), Some(raw));
    assert_eq!(all_list.photos().len(), shown);
    assert_eq!(all_list.photos().as_slice(), cat.query(&all, &sort));
    Ok(())
}

/// A single fixture supplies five independently cold catalog clones. Measure
/// whole-photo traversals separately from metadata-column and listing construction.
/// No new on-disk catalog and no fixture regeneration between samples.
fn cold_queries(cat: &Catalog) -> Res<()> {
    let all = Filter::default();
    let sort = Sort::default();
    for i in 0..5 {
        let id_sum = once(&format!("cold_photo_scan_{i}"), || cat.photos().map(|p| std::hint::black_box(p.id.0)).sum::<u64>());
        assert_eq!(id_sum, once(&format!("cold_reverse_scan_{i}"), || cat.photos_before(None).map(|p| std::hint::black_box(p.id.0)).sum::<u64>()));
        let snapshot = cat.clone();
        assert_eq!(cat.len(), once(&format!("cold_count_{i}"), || snapshot.count(&all)));
        drop(snapshot);
        let snapshot = cat.clone();
        let listing = once(&format!("cold_listing_{i}"), || Listing::of(&snapshot, all.clone(), sort, false));
        assert_eq!(listing.photos().len(), cat.len());
    }
    Ok(())
}

/// The first query that needs something worked out, and then the same again.
fn first_and_again(cat: &Catalog, what: &str, filter: &Filter, sort: &Sort) -> Vec<PhotoId> {
    once(&format!("{what}_first"), || cat.query(filter, sort));
    time(what, || cat.query(filter, sort))
}

fn queries(cat: &mut Catalog, n: u64) -> Res<()> {
    let all = Filter::default();
    let sort = Sort::default();
    // what the photos' columns cost, made for the first question
    once("count_all_cold", || cat.count(&all));
    mem("columns");
    let view = first_and_again(cat, "query_all_capture_date", &all, &sort);
    first_and_again(cat, "query_all_file_name", &all, &Sort { key: SortKey::FileName, ..sort });
    first_and_again(cat, "query_all_rating", &all, &Sort { key: SortKey::Rating, ..sort });
    first_and_again(cat, "query_all_import_date", &all, &Sort { key: SortKey::ImportDate, ..sort });
    first_and_again(cat, "query_all_file_size", &all, &Sort { key: SortKey::FileSize, ..sort });
    let text = |t: &str| Filter { text: t.into(), ..Default::default() };
    let rules = |r: serde_json::Value| -> Res<Filter> { Ok(Filter { rule_set: Some(serde_json::from_value(r)?), ..Default::default() }) };
    first_and_again(cat, "query_picks", &Filter { flag: Some(Flag::Pick), ..Default::default() }, &sort);
    first_and_again(cat, "query_year", &Filter { date: Some("2016".into()), ..Default::default() }, &sort);
    first_and_again(cat, "query_text", &text("subject 42"), &sort);
    first_and_again(cat, "query_text_name", &text("img_4242"), &sort);
    first_and_again(cat, "query_field_iso", &text("iso:>800 camera:sony"), &sort);
    let smart = serde_json::json!({"rules": [{"field": "rating", "op": "gte", "value": 3}, {"field": "camera", "op": "contains", "value": "sony"},
        {"field": "captureDate", "op": "after", "value": "2015"}]});
    first_and_again(cat, "query_rules", &rules(smart)?, &sort);
    searches(cat, mid(&view)?, &sort)?;
    time("count_rejects", || cat.count(&Filter { flag: Some(Flag::Reject), ..Default::default() }));
    time("date_groups", || cat.date_groups());
    time("date_runs", || cat.date_runs(&view, SortKey::CaptureDate, GroupBy::Day));
    time("folder_tree", || cat.folder_tree());
    once("keywords_first", || cat.keywords());
    time("keywords", || cat.keywords());
    time("people", || cat.people());
    time("arrange_stacks", || cat.arrange_stacks(&view));
    time("burst_index", || cat.burst_index());
    mem("queried");

    // culling: one flag change and what the view has to do to follow it
    let mid = mid(&view)?;
    let mut k = 0u32;
    time("flag_one_apply", || {
        k += 1;
        cat.apply(Op::SetFlag { id: mid, flag: if k.is_multiple_of(2) { Flag::Pick } else { Flag::None } })
    })?;
    time("follow_one", || cat.follow(&view, &[mid], &all, &sort, None));
    let burst: Vec<PhotoId> = view.iter().skip(n as usize / 3).take(20).copied().collect();
    time("commit_burst_20", || {
        k += 1;
        let ops = burst.iter().map(|id| Op::SetFlag { id: *id, flag: if k.is_multiple_of(2) { Flag::Reject } else { Flag::None } }).collect();
        cat.apply(Op::Batch { ops })
    })?;

    // the same with every burst in a collapsed stack, as an archive of bursts has them
    let mut by_time = cat.query(&all, &Sort { ascending: true, ..sort });
    by_time.truncate(by_time.len() / 2);
    let groups = cat.auto_stack_groups(&by_time, 1.0);
    println!("size stacks {}", groups.len());
    once("make_stacks", || -> Res<()> {
        for group in groups {
            let id = cat.alloc_stack_id();
            cat.apply(Op::AddStack { stack: lightcraft_catalog::Stack { id, photos: group, collapsed: true } })?;
        }
        Ok(())
    })?;
    time("arrange_stacks_collapsed", || cat.arrange_stacks(&view));
    time("key_press_catalog_total", || -> Res<Vec<PhotoId>> {
        k += 1;
        cat.apply(Op::SetFlag { id: mid, flag: if k.is_multiple_of(2) { Flag::Pick } else { Flag::None } })?;
        let list = cat.follow(&view, &[mid], &all, &sort, None);
        Ok(cat.arrange_stacks(&list))
    })?;
    followed(cat, mid, burst.first().copied().ok_or("empty archive")?)?;
    mem("culled");
    Ok(())
}

fn mid(view: &[PhotoId]) -> Res<PhotoId> {
    Ok(view.get(view.len() / 2).copied().ok_or("empty archive")?)
}

/// Stops, pairs, the search language and what is counted for a list.
fn searches(cat: &mut Catalog, mid: PhotoId, sort: &Sort) -> Res<()> {
    let all = Filter::default();
    let text = |t: &str| Filter { text: t.into(), ..Default::default() };
    let stops = once("stops_first", || cat.stops());
    println!("size stops {} of {} photos, {} stacks", stops.len(), stops.photos(), stops.stacks());
    drop(stops);
    mem("stops");
    let mut k = 0u8;
    let mut edit = |what: &str, op: &dyn Fn(u8) -> Op| -> Res<()> {
        time(what, || {
            k += 1;
            cat.apply(op(k % 2)).map(|_| cat.stops().len())
        })?;
        Ok(())
    };
    edit("stops_after_a_flag", &|k| Op::SetFlag { id: mid, flag: if k == 0 { Flag::Pick } else { Flag::None } })?;
    edit("stops_after_a_rename", &|k| Op::SetFile {
        id: mid,
        file_name: format!("moved_{k}.CR2"),
        source: Source::File { path: format!("/Volumes/Archive/moved_{k}.CR2") },
    })?;
    let hint = |k: u8| if k == 0 { StopHint::Break } else { StopHint::Join };
    edit("stops_after_a_split", &|k| Op::SetStopHint { id: mid, hint: hint(k) })?;
    edit("stops_after_a_capture_time", &|k| Op::SetCaptured { id: mid, captured: Some(format!("20{}6-05-14T10:00:00", k)) })?;

    let pairs = |pairs| Op::SetLibrarySettings { settings: LibrarySettings { pairs, ..Default::default() } };
    cat.apply(pairs(false))?;
    let unpaired = cat.count(&all);
    once("pair_all", || cat.apply(pairs(true)))?;
    println!("size companions {}", unpaired - cat.count(&all));
    time("companion_of_1000", || (1..=1000).filter(|id| cat.companion_of(PhotoId(id * 900)).is_some()).count());

    for (name, words) in [
        ("query_compound", "(picks OR rating:4+) date:2009..2016 camera:nikon,canon iso:400..1600 -keyword:places"),
        ("query_or_of_words", "\"subject 42\" OR img_4242 OR lens:85mm"),
        ("query_burst", "burst:10+ undecided"),
        ("query_folder", "folder:2016 -has:gps"),
        ("query_has_jpeg", "has:raw has:jpeg"),
    ] {
        let found = first_and_again(cat, name, &text(words), sort);
        println!("size {name} {}", found.len());
    }
    time("read_search", || cat.read_search("picks date:2016 camera:d750 -keyword:travel (rating:3+ OR burst:10+)"));
    time("complete_search_word", || cat.complete_search("subj", 4, 10));
    time("complete_search_date", || cat.complete_search("date:2016", 9, 10));
    let shown = text("undecided");
    time("tallies", || cat.tallies(&all, &shown));
    time("calendar", || cat.calendar(&all));
    Ok(())
}

/// The same edits with the lists and the counts kept, and brought up to date by what each edit touched.
fn followed(cat: &mut Catalog, mid: PhotoId, stacked: PhotoId) -> Res<()> {
    let smart = [
        serde_json::json!({"rules": [{"field": "flag", "op": "is", "value": "pick"}, {"field": "rating", "op": "gte", "value": 3}]}),
        serde_json::json!({"rules": [{"field": "camera", "op": "contains", "value": "sony"}, {"field": "stacked", "op": "is", "value": true}]}),
        serde_json::json!({"rules": [{"field": "missing", "op": "is", "value": "keywords"}, {"field": "flag", "op": "isNot", "value": "rejected"}]}),
    ];
    for (id, rules) in (1..).zip(smart) {
        let filter = Filter { rule_set: Some(serde_json::from_value(rules)?), ..Default::default() };
        let album = Album { smart: Some(Box::new(filter)), ..Album::new(AlbumId(id), "Smart") };
        cat.apply(Op::AddAlbum { album })?;
    }
    let mut tally = time("album_tally", || AlbumTally::of(cat));
    time("library_counts", || cat.library_counts());
    time("gear_counts", || cat.gear_counts());
    let by_date = Sort::default();
    let kept = Filter { flags: vec![Flag::None, Flag::Pick], ..Default::default() };
    let mut all = once("listing_all", || Listing::of(cat, Filter::default(), by_date, true));
    let mut left = once("listing_not_rejected", || Listing::of(cat, kept, by_date, true));
    let mut rated = once("listing_by_rating", || Listing::of(cat, Filter::default(), Sort { key: SortKey::Rating, ..by_date }, true));
    let mut k = 0u8;
    let mut press = |what: &str, list: &mut Listing, op: &dyn Fn(u8) -> Op| -> Res<()> {
        time(what, || -> Res<()> {
            k += 1;
            cat.apply(op(k % 2))?;
            list.refresh(cat, None);
            if !tally.update(cat) {
                tally = AlbumTally::of(cat);
            }
            cat.library_counts();
            Ok(())
        })
    };
    let flag = |k: u8| Op::SetFlag { id: mid, flag: if k == 0 { Flag::Reject } else { Flag::Pick } };
    press("key_press_flag", &mut all, &flag)?;
    press("key_press_flag_leaves_the_list", &mut left, &flag)?;
    press("key_press_rate_moves_in_the_list", &mut rated, &|k| Op::SetRating { id: mid, rating: 2 + k })?;
    let stack = cat.stack_of(stacked).or_else(|| cat.stacks().next()).cloned().ok_or("no stacks")?;
    all.refresh(cat, None);
    let mut collapsed = stack.collapsed;
    time("open_or_close_a_stack", || -> Res<()> {
        collapsed = !collapsed;
        cat.apply(Op::SetStack { id: stack.id, photos: stack.photos.clone(), collapsed })?;
        all.refresh(cat, None);
        Ok(())
    })?;
    let shown = all.photos().clone();
    time("date_runs_stacked", || cat.date_runs(&shown, SortKey::CaptureDate, GroupBy::Day));
    Ok(())
}
