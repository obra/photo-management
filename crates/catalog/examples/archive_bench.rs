//! What a photographer's whole archive costs: twenty years of raws and JPEGs, a third or more of
//! them shot in bursts, opened, searched, sorted, culled and saved.
//!
//! ```text
//! cargo run --release -p lightcraft-catalog --example archive_bench -- <dir> [photos=1000000] [queries]
//! ```
//!
//! `<dir>` is a scratch directory (wiped). `queries` leaves out saving and opening. Prints one
//! `bench <name> <ms> <ms this thread ran>` line per measurement and `mem <name> <MB>` lines (Linux: resident set), so a
//! script can compare runs.

use std::time::Instant;

use lightcraft_catalog::tally::AlbumTally;
use lightcraft_catalog::{
    Album, AlbumId, Catalog, Filter, Flag, FsStore, GroupBy, Journal, LibrarySettings, Listing, MediaKind, Op, Photo, PhotoId, Sort, SortKey, Source,
    StopHint,
};

type Res<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

/// Resident memory in MB (Linux only).
fn rss_mb() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = s.lines().find(|l| l.starts_with("VmRSS:"))?;
    line.split_whitespace().nth(1)?.parse::<f64>().ok().map(|kb| kb / 1024.0)
}

fn mem(what: &str) {
    if let Some(mb) = rss_mb() {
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

/// The JPEG that came with `raw`.
fn beside(raw: &Photo, id: u64) -> Photo {
    let as_jpeg = |name: &str| name.replace(".NEF", ".JPG");
    let mut p = raw.clone();
    p.id = PhotoId(id);
    p.file_name = as_jpeg(&p.file_name);
    if let Source::File { path } = &mut p.source {
        *path = as_jpeg(path);
    }
    p.kind = MediaKind::Image;
    p.format = "JPEG".into();
    p.file_size /= 5;
    p.content_hash = Some(format!("{:032x}", lightcraft_catalog::mix64(id)));
    p
}

/// The archive's photos: shoots on some days of twenty years, in capture order.
fn archive(n: u64) -> Vec<Photo> {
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
                    p.as_shot_wb = Some((5200.0, 3.0));
                    p.develop = std::sync::Arc::new(p.import_defaults());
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
                // (one of the bodies was set to write a JPEG beside each raw)
                let jpeg = (body.0.ends_with("D750") && (out.len() as u64) + 1 < n).then(|| beside(&p, i + 2));
                out.push(p);
                out.extend(jpeg);
                s += 1;
            }
        }
    }
    out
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

fn main() -> Res<()> {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().ok_or("usage: archive_bench <scratch dir> [photos]")?);
    let n: u64 = args.next().map_or(Ok(1_000_000), |a| a.parse())?;
    if args.next().as_deref() == Some("queries") {
        let mut cat = generated(n)?;
        return queries(&mut cat, n);
    }
    let _ = std::fs::remove_dir_all(&dir);
    mem("start");
    {
        let cat = generated(n)?;
        let (mut j, _, _) = Journal::open(Box::new(FsStore::open(&dir)?))?;
        once("snapshot_first", || j.snapshot(&cat))?;
        println!("size snapshot_bytes_per_photo {:.0}", j.snapshot_bytes() as f64 / n as f64);
        mem("after_snapshot");
    }
    mem("dropped");
    let store = FsStore::open(&dir)?;
    let (mut j, mut cat, _) = once("open", || Journal::open(Box::new(store)))?;
    mem("opened");
    assert_eq!(cat.len() as u64, n);
    queries(&mut cat, n)?;
    time("append_one_fsync", || j.append(&[Op::SetFlag { id: PhotoId(n / 2), flag: Flag::Pick }]))?;
    once("snapshot_background_blocking", || j.snapshot_in_background(&cat))?;
    once("snapshot_background_total", || j.wait())?;
    mem("end");
    drop(j);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

fn generated(n: u64) -> Res<Catalog> {
    let photos = once("generate", || archive(n));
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
