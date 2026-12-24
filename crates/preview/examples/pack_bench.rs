//! What the pack store costs: the index at a million pictures (tiny ones: real ones would be 12 GB), and the throughput
//! with real-sized pictures. Everything it writes goes into a folder of its own, which it removes again.
//!
//! `cargo run --release -p lightcraft-preview --example pack_bench -- [--entries N] [--pictures N] [--dir FOLDER]`
//!
//! Reads come from the system's file cache mostly, so they show what the store adds to the disk's own time.

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    native::run();
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use lightcraft_preview::Hash128;
    use lightcraft_preview::pack::{Class, Kind, KindOptions, Options, PackStore};

    const THUMB: usize = 12 << 10;
    const CULL: usize = 400 << 10;

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn argument(name: &str) -> Option<String> {
        std::env::args().skip_while(|a| a != name).nth(1)
    }

    fn number(name: &str, default: u64) -> u64 {
        argument(name).and_then(|n| n.parse().ok()).unwrap_or(default)
    }

    pub fn run() {
        let base = argument("--dir").map_or_else(std::env::temp_dir, PathBuf::from);
        let folder = Folder(base.join(format!("pack-bench-{}", std::process::id())));
        let (entries, pictures) = (number("--entries", 1_000_000), number("--pictures", 50_000));
        index(&folder.0.join("index"), entries);
        thumbs(&folder.0.join("thumbs"), pictures);
        one_file_each(&folder.0.join("files"), pictures);
        culls(&folder.0.join("culls"), pictures / 25);
    }

    fn key(n: u64) -> Hash128 {
        lightcraft_preview::hash_bytes(&n.to_le_bytes())
    }

    /// The numbers below `n` in an order without a pattern.
    fn shuffled(n: u64) -> Vec<u64> {
        let mut all: Vec<u64> = (0..n).collect();
        all.sort_by_cached_key(|i| key(i ^ 0x5EED).0);
        all
    }

    /// Bytes that don't compress and differ per picture.
    fn picture(n: u64, len: usize) -> Vec<u8> {
        (0..len / 16 + 1).flat_map(|i| (key(n).0.wrapping_mul(2 * i as u128 + 1)).to_le_bytes()).take(len).collect()
    }

    fn options(budget: u64) -> Options {
        let kind = KindOptions { version: 1, budget };
        Options { thumbs: kind, culls: kind, ..Options::default() }
    }

    fn open(dir: &Path, budget: u64) -> PackStore {
        PackStore::open(dir, &options(budget)).expect("the bench folder can be opened")
    }

    fn timed<T>(what: &str, work: impl FnOnce() -> T) -> (T, Duration) {
        let start = Instant::now();
        let result = work();
        let took = start.elapsed();
        println!("  {what:<58} {:>10.1} ms", took.as_secs_f64() * 1e3);
        (result, took)
    }

    fn rate(bytes: u64, took: Duration) -> f64 {
        bytes as f64 / took.as_secs_f64() / 1e6
    }

    fn percentiles(mut times: Vec<Duration>) -> String {
        times.sort_unstable();
        let at = |p: usize| times.get((times.len() * p / 1000).min(times.len().saturating_sub(1))).map_or(0.0, |t| t.as_secs_f64() * 1e6);
        format!("p50 {:.0} us, p99 {:.0} us, p99.9 {:.0} us, worst {:.0} us", at(500), at(990), at(999), at(1000))
    }

    /// Bytes of memory the process holds (Linux only).
    fn resident() -> Option<u64> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
        line.trim().trim_end_matches(" kB").parse::<u64>().ok().map(|kb| kb << 10)
    }

    fn index(dir: &Path, entries: u64) {
        println!("index of {entries} pictures (16 bytes each)");
        let store = open(dir, u64::MAX);
        timed("put them all", || {
            for n in 0..entries {
                store.put(Kind::Thumb, key(n), (256, 171), &n.to_le_bytes().repeat(2), Class::Rest).expect("put");
            }
        });
        timed("bring the index file up to date and close", || store.close());
        drop(store);
        let size: u64 = std::fs::read_dir(dir)
            .expect("list")
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "lcidx"))
            .map(|e| e.metadata().map_or(0, |m| m.len()))
            .sum();
        println!("  index file: {:.1} MB", size as f64 / 1e6);
        for _ in 0..3 {
            timed("open", || open(dir, u64::MAX));
        }
        let before = resident();
        let store = open(dir, u64::MAX);
        println!("  memory: {:.1} bytes per picture", store.index_memory() as f64 / entries as f64);
        if let (Some(before), Some(after)) = (before, resident()) {
            println!("  memory of the process grew by {:.1} bytes per picture", after.saturating_sub(before) as f64 / entries as f64);
        }
        let order: Vec<Hash128> = shuffled(entries).into_iter().map(key).collect();
        let (there, took) = timed("is it there? for all of them, in no order", || order.iter().filter(|k| store.contains(Kind::Thumb, **k)).count());
        println!("  {:.0} ns each; {there} are there", took.as_secs_f64() * 1e9 / entries as f64);
        timed("give 100,000 of them another class", || store.set_class(Kind::Thumb, &order[..order.len().min(100_000)], Class::Keep));
        timed("write that down", || store.flush().expect("flush"));
        drop(store);
        for file in std::fs::read_dir(dir).expect("list").flatten().filter(|e| e.path().extension().is_some_and(|x| x == "lcidx")) {
            std::fs::remove_file(file.path()).expect("remove");
        }
        let (store, _) = timed("open without an index file (it is made again)", || open(dir, u64::MAX));
        assert_eq!(store.stats(Kind::Thumb).pictures as u64, entries);
    }

    fn thumbs(dir: &Path, count: u64) {
        println!("{count} thumbnails of 12 KB");
        let bytes = count * THUMB as u64;
        let all: Vec<Vec<u8>> = (0..64).map(|n| picture(n, THUMB)).collect();
        let store = open(dir, u64::MAX);
        let (_, took) = timed("put", || {
            for n in 0..count {
                store.put(Kind::Thumb, key(n), (256, 171), &all[n as usize % 64], Class::Rest).expect("put");
            }
        });
        println!("  {:.0} MB/s, {:.0} per second", rate(bytes, took), count as f64 / took.as_secs_f64());
        let order = shuffled(count);
        let mut times = Vec::with_capacity(order.len());
        let (_, took) = timed("get, one at a time, in no order", || {
            for n in &order {
                let start = Instant::now();
                let found = store.get(Kind::Thumb, key(*n));
                times.push(start.elapsed());
                assert!(found.is_some());
            }
        });
        println!("  {:.0} MB/s; {}", rate(bytes, took), percentiles(times));
        let screens: Vec<Vec<Hash128>> = (0..count).collect::<Vec<_>>().chunks(60).map(|c| c.iter().copied().map(key).collect()).collect();
        let mut found = 0;
        let (_, took) = timed("get by the screenful (60), in the order they were put", || {
            for screen in &screens {
                store.get_many(Kind::Thumb, screen, |_, p| found += u64::from(p.is_some()));
            }
        });
        println!("  {:.0} MB/s, {:.2} ms a screen", rate(found * THUMB as u64, took), took.as_secs_f64() * 1e3 / screens.len() as f64);
        let gone: Vec<Hash128> = (0..count).filter(|n| n % 2 == 0).map(key).collect();
        timed("remove every other one", || store.remove(Kind::Thumb, &gone).expect("remove"));
        let mut steps = Vec::new();
        let (_, took) = timed("tidy, 4 MB a step", || {
            loop {
                let start = Instant::now();
                let step = store.tidy(4 << 20).expect("tidy");
                steps.push(start.elapsed());
                if !step.more {
                    break;
                }
            }
        });
        println!("  {:.0} MB/s in {} steps; {}", rate(bytes / 2, took), steps.len(), percentiles(steps));
        println!("  {} files for {:.0} MB", std::fs::read_dir(dir).map_or(0, Iterator::count), store.stats(Kind::Thumb).on_disk as f64 / 1e6);
    }

    fn one_file_each(dir: &Path, count: u64) {
        println!("the same as one file each, for comparison");
        let bytes = picture(1, THUMB);
        let path = |n: u64| dir.join(format!("{:02x}", key(n).0 >> 120)).join(key(n).to_string());
        timed("write", || {
            for n in 0..count {
                let path = path(n);
                if let Some(shard) = path.parent() {
                    let _ = std::fs::create_dir_all(shard);
                }
                std::fs::write(&path, &bytes).expect("write");
            }
        });
        let mut times = Vec::new();
        timed("read, in no order", || {
            for n in shuffled(count) {
                let start = Instant::now();
                assert!(std::fs::read(path(n)).is_ok());
                times.push(start.elapsed());
            }
        });
        println!("  {}", percentiles(times));
        timed("delete", || std::fs::remove_dir_all(dir).expect("delete"));
    }

    /// Twice the budget is put in while a reader steps through a run that has to stay.
    fn culls(dir: &Path, count: u64) {
        let budget = count * CULL as u64 / 2;
        println!("{count} cull previews of 400 KB into a budget of {:.0} MB, with a reader", budget as f64 / 1e6);
        let store = open(dir, budget);
        let all: Vec<Vec<u8>> = (0..32).map(|n| picture(n, CULL)).collect();
        let put = |n: u64, class| store.put(Kind::Cull, key(n), (2048, 1365), &all[n as usize % 32], class).expect("put");
        (0..100).for_each(|n| put(n, Class::Run));
        let writing = AtomicBool::new(true);
        std::thread::scope(|s| {
            let reader = s.spawn(|| {
                let mut times = Vec::new();
                while writing.load(Ordering::Relaxed) {
                    for n in 0..100 {
                        let start = Instant::now();
                        assert!(store.get(Kind::Cull, key(n)).is_some(), "the run stays");
                        times.push(start.elapsed());
                    }
                }
                times
            });
            let (_, took) = timed("put, with upkeep", || {
                for n in 100..count {
                    put(n, Class::Rest);
                    if n % 10 == 0 {
                        store.tidy(4 << 20).expect("tidy");
                    }
                }
            });
            println!(
                "  {:.0} MB/s; {} dropped; {:.0} MB on disk",
                rate((count - 100) * CULL as u64, took),
                store.counters().evicted,
                store.stats(Kind::Cull).on_disk as f64 / 1e6
            );
            writing.store(false, Ordering::Relaxed);
            println!("  the reader meanwhile: {}", reader.join().map(percentiles).unwrap_or_default());
        });
    }
}
