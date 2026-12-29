use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::files::{Files, RealFiles};
use super::format::{INDEX_HEADER, PACK_HEADER, RECORD};
use super::open::World;
use super::table::{Held, Table};
use super::write::Role;
use super::{Access, Class, Kind, KindOptions, MAX_OPEN, OpenError, Options, PackError, PackStore, Room, Tidied, Why};
use crate::{Hash128, hash_bytes};

/// A folder of the test's own, gone when it ends.
struct Folder(PathBuf);

impl Folder {
    fn new(tag: &str) -> Folder {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("lc-packs-{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        Folder(dir)
    }

    fn files(&self, start: &str) -> Vec<PathBuf> {
        let named = |p: &PathBuf| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(start));
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().path()).filter(named).collect();
        files.sort();
        files
    }

    fn lose_index(&self) {
        self.files("index-").iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    /// All its files, to be put back later: what is there when a process is killed now, or what a backup holds.
    fn copy(&self) -> Vec<(PathBuf, Vec<u8>)> {
        self.files("").into_iter().map(|f| (f.clone(), std::fs::read(f).unwrap())).collect()
    }

    fn put_back<'a>(&self, files: impl IntoIterator<Item = &'a (PathBuf, Vec<u8>)>) {
        self.files("").iter().for_each(|f| std::fs::remove_file(f).unwrap());
        files.into_iter().for_each(|(f, bytes)| std::fs::write(f, bytes).unwrap());
    }

    fn pack_bytes(&self) -> u64 {
        ["thumb-", "cull-"].iter().flat_map(|k| self.files(k)).map(|p| p.metadata().unwrap().len()).sum()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Repeatable random numbers (splitmix64).
struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.roll() % n
    }

    fn class(&mut self) -> Class {
        Class::ALL[self.below(4) as usize]
    }
}

fn key(n: u64) -> Hash128 {
    hash_bytes(&n.to_le_bytes())
}

/// Bytes that only `key` has, in this `edition` of it.
fn picture(key: Hash128, edition: u64, len: usize) -> Vec<u8> {
    let mut dice = Dice(key.0 as u64 ^ (edition << 32));
    let mut bytes: Vec<u8> = (0..len / 8 + 1).flat_map(|_| dice.roll().to_le_bytes()).collect();
    bytes.truncate(len);
    bytes
}

fn options(budget: u64, pack_bytes: u32) -> Options {
    let kind = KindOptions { version: 1, budget };
    Options { thumbs: kind, culls: kind, pack_bytes }
}

const NO_LIMIT: u64 = u64::MAX;

/// Open the store as it is, but for waiting until the disk has everything.
fn open(dir: &Folder, options: &Options) -> PackStore {
    PackStore::open_in(world(Faulty::after(Trouble::Killed, i64::MAX)).0, &dir.0, options).unwrap()
}

fn drop_and_open(store: PackStore, dir: &Folder, options: &Options) -> PackStore {
    drop(store);
    open(dir, options)
}

fn tidy_all(store: &PackStore) -> Tidied {
    let mut all = Tidied::default();
    for _ in 0..10_000 {
        let step = store.tidy(4 << 10).unwrap();
        all.moved += step.moved;
        all.freed += step.freed;
        if !step.more {
            return all;
        }
    }
    panic!("tidying does not come to an end");
}

/// What goes wrong, and when.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Trouble {
    /// One operation fails.
    Once,
    /// The disk is full from here on: what writes fails, what deletes works.
    Full,
    /// The process is killed here: this operation is cut short, and nothing after it happens.
    Killed,
}

/// The real disk, until it isn't.
struct Faulty {
    trouble: Trouble,
    /// Operations before it.
    left: AtomicI64,
    over: AtomicBool,
}

impl Faulty {
    fn after(trouble: Trouble, operations: i64) -> Arc<Faulty> {
        Arc::new(Faulty { trouble, left: AtomicI64::new(operations), over: AtomicBool::new(false) })
    }

    fn hit(&self) -> bool {
        self.left.load(Ordering::Relaxed) < 0
    }

    fn fails(&self, needs_room: bool) -> Option<io::Error> {
        let left = self.left.fetch_sub(1, Ordering::Relaxed);
        let full = || Some(io::ErrorKind::StorageFull.into());
        match self.trouble {
            _ if left > 0 || self.over.load(Ordering::Relaxed) => None,
            Trouble::Once if left == 0 => Some(io::Error::other("the cable is loose")),
            Trouble::Once => None,
            Trouble::Full => needs_room.then(full).flatten(),
            Trouble::Killed => Some(io::Error::other("killed")),
        }
    }
}

impl Files for Faulty {
    fn create(&self, path: &Path) -> io::Result<File> {
        self.fails(true).map_or_else(|| RealFiles.create(path), Err)
    }
    fn write_at(&self, file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
        let first = self.left.load(Ordering::Relaxed) == 0;
        match self.fails(true) {
            None => RealFiles.write_at(file, bytes, at),
            Some(e) => {
                if first || self.trouble == Trouble::Full {
                    RealFiles.write_at(file, &bytes[..bytes.len() * 2 / 3], at)?;
                }
                Err(e)
            }
        }
    }
    fn set_len(&self, file: &File, len: u64) -> io::Result<()> {
        self.fails(false).map_or_else(|| RealFiles.set_len(file, len), Err)
    }
    /// (No power cut is played here, so nothing has to wait for the disk.)
    fn sync(&self, _: &File) -> io::Result<()> {
        self.fails(false).map_or(Ok(()), Err)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.fails(false).map_or_else(|| RealFiles.rename(from, to), Err)
    }
    fn remove(&self, path: &Path) -> io::Result<()> {
        self.fails(false).map_or_else(|| RealFiles.remove(path), Err)
    }
}

fn world(files: Arc<dyn Files>) -> (World, Arc<AtomicU16>) {
    let day = Arc::new(AtomicU16::new(20_000));
    let clock = day.clone();
    (World { files, clock: Arc::new(move || clock.load(Ordering::Relaxed)) }, day)
}

/// What a store should hold.
#[derive(Clone, Debug, PartialEq)]
struct Expected {
    edition: u64,
    len: usize,
    size: (u32, u32),
    class: Class,
}

#[derive(Default)]
struct Model {
    held: HashMap<(Kind, u64), Expected>,
    editions: u64,
}

impl Model {
    fn put(&mut self, store: &PackStore, kind: Kind, n: u64, len: usize, class: Class) -> Result<(), PackError> {
        self.editions += 1;
        let one = Expected { edition: self.editions, len, size: (len as u32 % 300 + 1, 7), class };
        store.put(kind, key(n), one.size, &picture(key(n), one.edition, len), class)?;
        self.held.insert((kind, n), one);
        Ok(())
    }

    fn remove(&mut self, store: &PackStore, kind: Kind, n: u64) -> Result<(), PackError> {
        let there = self.held.contains_key(&(kind, n));
        assert_eq!(store.remove(kind, &[key(n)])?, usize::from(there));
        self.held.remove(&(kind, n));
        Ok(())
    }

    /// Whether `store` holds the right picture for `n`, or none. Panics on a wrong one.
    fn has(&self, store: &PackStore, kind: Kind, n: u64) -> bool {
        let Some(found) = store.get(kind, key(n)) else { return false };
        let one = self.held.get(&(kind, n)).unwrap_or_else(|| panic!("{kind:?} {n} should be gone"));
        assert_eq!(found.bytes(), picture(key(n), one.edition, one.len), "{kind:?} {n}");
        assert_eq!((found.width, found.height), one.size);
        true
    }

    /// The store holds this and nothing else.
    fn check(&self, store: &PackStore, keys: u64) {
        for kind in Kind::ALL {
            for n in 0..keys {
                assert_eq!(store.contains(kind, key(n)), self.held.contains_key(&(kind, n)), "{kind:?} {n}");
                assert_eq!(self.has(store, kind, n), self.held.contains_key(&(kind, n)), "{kind:?} {n}");
            }
            let here = self.held.iter().filter(|h| h.0.0 == kind);
            let bytes: u64 = here.clone().map(|h| (h.1.len + RECORD) as u64).sum();
            assert_eq!((store.stats(kind).pictures, store.stats(kind).bytes), (here.count(), bytes));
        }
    }

    fn check_classes(&self, store: &PackStore) {
        for ((kind, n), one) in &self.held {
            assert_eq!(store.info(*kind, key(*n)).map(|i| i.class), Some(one.class), "{kind:?} {n}");
        }
    }
}

const KEYS: u64 = 60;

/// One random step of a store's life.
fn step(dice: &mut Dice, store: &PackStore, model: &mut Model) -> Result<(), PackError> {
    let (kind, n) = (Kind::ALL[dice.below(2) as usize], dice.below(KEYS));
    match dice.below(20) {
        0..=8 => {
            let (len, class) = (1 + dice.below(600) as usize, dice.class());
            model.put(store, kind, n, len, class)
        }
        9..=11 => model.remove(store, kind, n),
        12..=13 => {
            let class = dice.class();
            store.set_class(kind, &[key(n)], class);
            if let Some(one) = model.held.get_mut(&(kind, n)) {
                one.class = class;
            }
            Ok(())
        }
        14 => store.flush(),
        15..=17 => store.tidy(1 + dice.below(3000) as usize).map(|_| ()),
        _ => {
            model.has(store, kind, n);
            Ok(())
        }
    }
}

#[test]
fn a_long_random_life_holds_what_a_map_holds() {
    let dir = Folder::new("random");
    let options = options(NO_LIMIT, 4 << 10);
    let (mut dice, mut model) = (Dice(1), Model::default());
    for round in 0..40 {
        let killed = Faulty::after(Trouble::Killed, i64::MAX);
        let store = PackStore::open_in(world(killed.clone()).0, &dir.0, &options).unwrap();
        for turn in 0..dice.below(400) {
            step(&mut dice, &store, &mut model).unwrap();
            if round % 9 == 8 && turn == 100 {
                store.clear(Kind::Thumb).unwrap();
                model.held.retain(|k, _| k.0 != Kind::Thumb);
            }
        }
        model.check(&store, KEYS);
        model.check_classes(&store);
        match round % 4 {
            // closed as it should be
            0 | 1 => {
                drop(store);
                let store = open(&dir, &options);
                model.check(&store, KEYS);
                model.check_classes(&store);
            }
            // killed: what the index file doesn't know is in the packs
            2 => {
                killed.left.store(0, Ordering::Relaxed);
                drop(store);
                model.check(&open(&dir, &options), KEYS);
            }
            _ => {
                drop(store);
                dir.lose_index();
                model.check(&open(&dir, &options), KEYS);
            }
        }
        // (a class that changed since the picture was written may be the old one after that)
        let store = open(&dir, &options);
        for ((kind, n), one) in &mut model.held {
            one.class = store.info(*kind, key(*n)).unwrap().class;
        }
        // waste is given back
        tidy_all(&store);
        assert!(dir.pack_bytes() < 2 * Kind::ALL.iter().map(|k| store.stats(*k).bytes).sum::<u64>() + (16 << 10));
        assert_eq!(dir.pack_bytes(), Kind::ALL.iter().map(|k| store.stats(*k).on_disk).sum::<u64>());
        assert_eq!(dir.files("index-").len(), 1);
    }
}

#[test]
fn whatever_write_fails_nothing_kept_is_lost() {
    for trouble in [Trouble::Once, Trouble::Full, Trouble::Killed] {
        let mut point = 0;
        loop {
            let dir = Folder::new("fault");
            // (a budget nobody reaches, so that the days pictures are used on count)
            let options = options(1 << 20, 3 << 10);
            let faulty = Faulty::after(trouble, point);
            let (mut dice, mut model) = (Dice(77), Model::default());
            let (outside, day) = world(faulty.clone());
            let store = PackStore::open_in(outside, &dir.0, &options).unwrap();
            for n in 0..240 {
                if n % 80 == 79 {
                    // a day later the index file is written anew
                    day.fetch_add(1, Ordering::Relaxed);
                }
                let before = store.access();
                if step(&mut dice, &store, &mut model).is_err() {
                    assert_ne!(store.access(), Access::ReadWrite, "a failed write is told");
                    assert!(faulty.hit());
                }
                if before == Access::ReadWrite && store.access() != before {
                    model.check(&store, KEYS);
                    if trouble == Trouble::Full {
                        assert_eq!(store.access(), Access::ReadOnly(Why::DiskFull));
                        assert_eq!(store.put(Kind::Thumb, key(0), (1, 1), b"x", Class::Run), Err(PackError::ReadOnly(Why::DiskFull)));
                    }
                }
                if trouble != Trouble::Killed && store.access() != Access::ReadWrite && n % 10 == 0 {
                    // somebody made room, or put the cable back
                    faulty.over.store(true, Ordering::Relaxed);
                    store.resume();
                }
            }
            model.check(&store, KEYS);
            drop(store);
            let store = open(&dir, &options);
            model.check(&store, KEYS);
            // and it goes on as if nothing had been
            for _ in 0..40 {
                step(&mut dice, &store, &mut model).unwrap();
            }
            model.check(&store, KEYS);
            drop(store);
            dir.lose_index();
            model.check(&open(&dir, &options), KEYS);
            if !faulty.hit() {
                assert!(point > 100, "the script writes too little to show anything");
                break;
            }
            point += 1;
        }
    }
}

/// Every picture that went was of a class no higher than any that stayed.
fn check_order(model: &Model, store: &PackStore, spared: (Kind, u64)) -> usize {
    let (stayed, gone): (Vec<_>, Vec<_>) = model.held.iter().filter(|h| h.0.0 == spared.0).partition(|((k, n), _)| store.contains(*k, key(*n)));
    let lowest = stayed.iter().filter(|h| *h.0 != spared).map(|h| h.1.class).min();
    let highest = gone.iter().map(|h| h.1.class).max();
    assert!(highest <= lowest || lowest.is_none(), "{highest:?} went while {lowest:?} stayed");
    gone.len()
}

#[test]
fn a_full_store_lets_the_least_wanted_go_and_stays_within_its_budget() {
    let dir = Folder::new("budget");
    let (budget, pack) = (256 << 10, 16 << 10);
    let options = options(budget, pack as u32);
    let (mut dice, mut model) = (Dice(5), Model::default());
    let mut store = open(&dir, &options);
    let mut evicted = 0;
    for turn in 0..6000 {
        let (n, class) = (dice.below(2000), dice.class());
        let len = 200 + dice.below(1800) as usize;
        let room = store.room(Kind::Cull, class);
        let free = store.stats(Kind::Cull).by_class.iter().skip(class as usize).take(1).map(|c| c.1).sum::<u64>() + room.free + room.lower;
        match model.put(&store, Kind::Cull, n, len, class) {
            Ok(()) => {}
            Err(e) => {
                assert_eq!(e, PackError::NoRoom);
                assert!(free < (len + RECORD) as u64, "refused though {free} bytes could be made free");
                continue;
            }
        }
        assert!(model.has(&store, Kind::Cull, n), "what was just put is there");
        let gone = check_order(&model, &store, (Kind::Cull, n));
        evicted += gone;
        model.held.retain(|(k, n), _| store.contains(*k, key(*n)));
        // (nobody tidies here: putting keeps the packs within reason by itself)
        assert!(store.stats(Kind::Cull).on_disk <= budget + 4 * pack, "{:?}", store.stats(Kind::Cull));
        if turn % 1500 == 1499 {
            tidy_all(&store);
            assert!(store.stats(Kind::Cull).on_disk <= budget, "{:?}", store.stats(Kind::Cull));
            drop(store);
            store = open(&dir, &options);
            model.check(&store, 2000);
        }
    }
    assert!(evicted > 1000);
    // the thumbnails have a budget of their own
    model.put(&store, Kind::Thumb, 1, 100, Class::Rest).unwrap();
    // a smaller budget takes hold with the next upkeep
    store.set_budget(Kind::Cull, budget / 4);
    tidy_all(&store);
    assert!(store.stats(Kind::Cull).on_disk <= budget / 4);
    assert!(model.has(&store, Kind::Thumb, 1));
    check_order(&model, &store, (Kind::Cull, u64::MAX));
}

#[test]
fn what_was_not_used_for_longest_goes_first_also_after_a_restart() {
    let dir = Folder::new("used");
    let options = options(100 << 10, 8 << 10);
    let (outside, day) = world(Faulty::after(Trouble::Killed, i64::MAX));
    let mut store = PackStore::open_in(outside.clone(), &dir.0, &options).unwrap();
    let mut model = Model::default();
    for n in 0..80 {
        model.put(&store, Kind::Cull, n, 1000, Class::Rest).unwrap();
    }
    store.flush().unwrap();
    day.fetch_add(1, Ordering::Relaxed);
    // (nothing is written that day)
    tidy_all(&store);
    let wanted: Vec<Hash128> = (0..20).map(key).collect();
    store.get_many(Kind::Cull, &wanted, |_, p| assert!(p.is_some()));
    tidy_all(&store);
    drop(store);
    store = PackStore::open_in(outside, &dir.0, &options).unwrap();
    for n in 100..125 {
        model.put(&store, Kind::Cull, n, 1000, Class::Rest).unwrap();
    }
    assert!(wanted.iter().all(|k| store.contains(Kind::Cull, *k)), "used yesterday");
    assert!((20..80).any(|n| !store.contains(Kind::Cull, key(n))), "something had to go");
}

#[test]
fn readers_go_on_while_pictures_are_dropped_and_moved() {
    let dir = Folder::new("threads");
    let store = PackStore::open(&dir.0, &options(400 << 10, 32 << 10)).unwrap();
    let len = |n: u64| 100 + (n as usize * 37) % 900;
    let put = |n: u64, class| store.put(Kind::Cull, key(n), (n as u32 % 1000 + 1, 1), &picture(key(n), 0, len(n)), class);
    // these are never to go; the others come and go all the time
    for n in 0..100 {
        put(n, Class::Run).unwrap();
    }
    let done = AtomicBool::new(false);
    let reads = AtomicU64::new(0);
    std::thread::scope(|s| {
        for reader in 0..4 {
            let (store, done, reads) = (&store, &done, &reads);
            s.spawn(move || {
                let mut dice = Dice(reader);
                let check = |n: u64, found: Option<super::Picture>| match found {
                    Some(p) => assert!(p.bytes() == picture(key(n), 0, len(n)) && p.width == n as u32 % 1000 + 1, "wrong picture for {n}"),
                    None => assert!(n >= 100, "{n} was lost"),
                };
                while !done.load(Ordering::Relaxed) {
                    let some: Vec<u64> = (0..20).map(|_| if dice.below(2) == 0 { dice.below(100) } else { dice.below(3000) }).collect();
                    let keys: Vec<Hash128> = some.iter().map(|n| key(*n)).collect();
                    store.get_many(Kind::Cull, &keys, |i, found| check(some[i], found));
                    some.iter().for_each(|n| check(*n, store.get(Kind::Cull, key(*n))));
                    reads.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        let tidier = s.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                store.tidy(8 << 10).unwrap();
                std::thread::yield_now();
            }
        });
        let mut dice = Dice(99);
        let mut turns = 0;
        while turns < 20_000 || reads.load(Ordering::Relaxed) < 200 {
            turns += 1;
            put(100 + dice.below(2900), Class::Rest).unwrap();
            // moves the ones that stay, too: their old packs fill up with waste
            if turns % 50 == 0 {
                put(dice.below(100), Class::Run).unwrap();
            }
        }
        done.store(true, Ordering::Relaxed);
        tidier.join().unwrap();
    });
    let counters = store.counters();
    assert!(counters.evicted > 1000 && counters.damaged == 0, "{counters:?}");
    drop(store);
    dir.lose_index();
    let store = PackStore::open(&dir.0, &options(400 << 10, 32 << 10)).unwrap();
    assert!((0..100).all(|n| store.get(Kind::Cull, key(n)).is_some_and(|p| p.bytes() == picture(key(n), 0, len(n)))));
}

#[test]
fn a_second_store_in_the_folder_reads_and_does_not_write() {
    let dir = Folder::new("two");
    let options = options(NO_LIMIT, 8 << 10);
    let mut model = Model::default();
    let first = PackStore::open(&dir.0, &options).unwrap();
    for n in 0..30 {
        model.put(&first, Kind::Thumb, n, 500, Class::Rest).unwrap();
    }
    let before = dir.pack_bytes();
    let second = PackStore::open(&dir.0, &options).unwrap();
    assert_eq!(second.access(), Access::ReadOnly(Why::InUse));
    model.check(&second, KEYS);
    assert_eq!(second.put(Kind::Thumb, key(99), (1, 1), b"x", Class::Rest), Err(PackError::ReadOnly(Why::InUse)));
    assert_eq!(second.remove(Kind::Thumb, &[key(1)]), Err(PackError::ReadOnly(Why::InUse)));
    assert!(second.tidy(1).is_err() && second.clear(Kind::Thumb).is_err());
    second.resume();
    assert_eq!(second.access(), Access::ReadOnly(Why::InUse));
    assert_eq!(dir.pack_bytes(), before);
    // the first one moves everything: the second may miss, but it never shows anything wrong
    (0..20).for_each(|n| model.put(&first, Kind::Thumb, n, 400, Class::Rest).unwrap());
    tidy_all(&first);
    for n in 0..30 {
        if let Some(p) = second.get(Kind::Thumb, key(n)) {
            assert!((0..=model.editions).any(|e| p.bytes() == picture(key(n), e, p.bytes().len())));
        }
    }
    first.close();
    assert_eq!(first.put(Kind::Thumb, key(99), (1, 1), b"x", Class::Rest), Err(PackError::ReadOnly(Why::Retired)));
    assert!(first.get(Kind::Thumb, key(1)).is_some(), "a closed store can still be read");
    let third = PackStore::open(&dir.0, &options).unwrap();
    assert_eq!(third.access(), Access::ReadWrite);
    model.check(&third, KEYS);
}

#[test]
fn a_new_version_of_one_kind_leaves_the_other_alone() {
    let dir = Folder::new("version");
    let mut options = options(NO_LIMIT, 4 << 10);
    let mut model = Model::default();
    let store = open(&dir, &options);
    for (n, kind) in (0..40).flat_map(|n| Kind::ALL.map(|k| (n, k))) {
        model.put(&store, kind, n, 300, Class::Keep).unwrap();
    }
    drop(store);
    options.thumbs.version = 2;
    let mut store = open(&dir, &options);
    model.held.retain(|k, _| k.0 == Kind::Cull);
    model.check(&store, KEYS);
    model.put(&store, Kind::Thumb, 3, 50, Class::Keep).unwrap();
    assert!(tidy_all(&store).freed > 40 * 300);
    assert_eq!(dir.files("thumb-").len(), 1, "the old ones are deleted");
    drop(store);
    store = open(&dir, &options);
    model.check(&store, KEYS);
}

#[test]
fn damage_costs_the_damaged_picture_and_no_other() {
    let options = options(NO_LIMIT, 8 << 10);
    let (mut damage_met, mut met_by_upkeep) = (0, 0);
    for seed in 0..60 {
        let dir = Folder::new("damage");
        let mut dice = Dice(seed);
        let mut model = Model::default();
        let store = open(&dir, &options);
        for n in 0..KEYS {
            model.put(&store, Kind::Cull, n, 100 + dice.below(500) as usize, Class::Rest).unwrap();
        }
        drop(store);
        let files = dir.files("cull-");
        let file = &files[dice.below(files.len() as u64) as usize];
        let mut bytes = std::fs::read(file).unwrap();
        // a stretch of nonsense somewhere in one pack: at most two records, one of them the last if it is at the end
        let at = PACK_HEADER + dice.below((bytes.len() - PACK_HEADER) as u64) as usize;
        let end = (at + 1 + dice.below(60) as usize).min(bytes.len());
        bytes[at..end].iter_mut().for_each(|b| *b = !*b);
        std::fs::write(file, &bytes).unwrap();
        if seed % 2 == 0 {
            dir.lose_index();
        }
        let store = open(&dir, &options);
        if seed % 3 == 0 {
            // the damage is not met by a reader first, but by the upkeep
            (0..KEYS).filter(|n| n % 2 == 0).for_each(|n| {
                store.remove(Kind::Cull, &[key(n)]).unwrap();
                model.held.remove(&(Kind::Cull, n));
            });
            assert!(tidy_all(&store).moved > 0);
            met_by_upkeep += store.counters().damaged;
        }
        let kept = (0..KEYS).filter(|n| model.has(&store, Kind::Cull, *n)).count();
        assert!((model.held.len() - 2..=model.held.len()).contains(&kept), "{kept} of {} left", model.held.len());
        damage_met += model.held.len() - kept;
        for n in 0..KEYS {
            assert_eq!(store.contains(Kind::Cull, key(n)), model.has(&store, Kind::Cull, n), "what can't be read is not said to be there");
        }
        let store = drop_and_open(store, &dir, &options);
        for n in 0..KEYS {
            assert_eq!(store.contains(Kind::Cull, key(n)), model.has(&store, Kind::Cull, n), "nor after a restart");
        }
        // made again, and the damage is gone with the pack that had it
        (0..KEYS).filter(|n| !store.contains(Kind::Cull, key(*n))).for_each(|n| model.put(&store, Kind::Cull, n, 90, Class::Rest).unwrap());
        model.check(&store, KEYS);
        tidy_all(&store);
        model.check(&store, KEYS);
    }
    assert!(damage_met >= 40 && met_by_upkeep > 0);
}

#[test]
fn files_cut_short_or_garbled_never_give_a_wrong_picture() {
    let options = options(NO_LIMIT, 4 << 10);
    for seed in 0..200 {
        let dir = Folder::new("garbled");
        let (mut dice, mut model) = (Dice(seed), Model::default());
        let store = open(&dir, &options);
        for _ in 0..150 {
            step(&mut dice, &store, &mut model).unwrap();
        }
        drop(store);
        let mut index_only = true;
        for file in dir.files("").iter().filter(|f| f.metadata().unwrap().len() > 0) {
            let is_index = file.extension().is_some_and(|e| e == "lcidx");
            if dice.below(3) > 0 && !is_index {
                continue;
            }
            index_only &= is_index;
            let mut bytes = std::fs::read(file).unwrap();
            let at = dice.below(bytes.len() as u64) as usize;
            match dice.below(3) {
                0 => bytes.truncate(at),
                1 => bytes[at..].fill(0),
                _ => bytes[at] ^= 1 << dice.below(8),
            }
            std::fs::write(file, bytes).unwrap();
        }
        let store = open(&dir, &options);
        // (a picture that was replaced or removed may come back when what said so is garbled; it is still one of that key)
        for (kind, n) in Kind::ALL.iter().flat_map(|k| (0..KEYS).map(move |n| (*k, n))) {
            let found = store.get(kind, key(n));
            if index_only {
                let expected = model.held.get(&(kind, n)).map(|one| picture(key(n), one.edition, one.len));
                assert_eq!(found.map(|p| p.bytes().to_vec()), expected);
            } else if let Some(p) = found {
                assert!((0..=model.editions).any(|e| p.bytes() == picture(key(n), e, p.bytes().len())));
            }
        }
        // and the store works
        let mut model = Model { editions: 1000, ..Default::default() };
        for n in 0..KEYS {
            model.put(&store, Kind::Thumb, n, 200, Class::Run).unwrap();
            model.put(&store, Kind::Cull, n, 200, Class::Run).unwrap();
        }
        tidy_all(&store);
        drop(store);
        model.check(&open(&dir, &options), KEYS);
    }
}

#[test]
fn a_batch_is_read_in_the_order_it_lies_on_disk() {
    let dir = Folder::new("batch");
    let store = open(&dir, &options(NO_LIMIT, 300 << 10));
    let mut model = Model::default();
    // (some far apart, some next to each other, some in another pack)
    for n in 0..40 {
        let len = if n % 5 == 0 { 100_000 } else { 200 };
        model.put(&store, Kind::Thumb, n, len, Class::Rest).unwrap();
    }
    let mut asked: Vec<u64> = (0..50).rev().collect();
    asked.push(7);
    let keys: Vec<Hash128> = asked.iter().map(|n| key(*n)).collect();
    let mut order = Vec::new();
    store.get_many(Kind::Thumb, &keys, |i, found| {
        let expected = model.held.get(&(Kind::Thumb, asked[i])).map(|one| picture(key(asked[i]), one.edition, one.len));
        assert_eq!(found.as_ref().map(|p| p.bytes().to_vec()), expected);
        order.push(i);
    });
    assert_eq!(order.iter().collect::<HashSet<_>>().len(), asked.len(), "each one once");
    let there: Vec<u64> = order.iter().map(|i| asked[*i]).filter(|n| *n < 40).collect();
    assert!(there.is_sorted() && there.len() == 41, "{there:?}");
}

#[test]
fn a_closed_gate_keeps_the_folder_as_it_is() {
    let dir = Folder::new("gate");
    let options = options(NO_LIMIT, 1 << 10);
    let store = open(&dir, &options);
    let (is_open, mut model) = (Arc::new(AtomicBool::new(true)), Model::default());
    let gate = is_open.clone();
    store.set_gate(Arc::new(move || gate.load(Ordering::Relaxed)));
    for n in 0..20 {
        model.put(&store, Kind::Thumb, n, 400, Class::Rest).unwrap();
    }
    for n in 0..15 {
        model.remove(&store, Kind::Thumb, n).unwrap();
    }
    // (what is open already is read all the same)
    model.check(&store, KEYS);
    is_open.store(false, Ordering::Relaxed);
    let files = dir.files("");
    assert_eq!(store.tidy(1 << 20), Err(PackError::ReadOnly(Why::Closed)));
    assert_eq!(store.clear(Kind::Thumb), Err(PackError::ReadOnly(Why::Closed)));
    let refused = (100..110).filter(|n| model.put(&store, Kind::Thumb, *n, 400, Class::Rest).is_err()).count();
    assert!(refused > 5, "no new pack is made");
    assert_eq!(dir.files(""), files);
    model.check(&store, KEYS);
    is_open.store(true, Ordering::Relaxed);
    assert!(tidy_all(&store).freed > 0);
    model.check(&store, KEYS);
    store.clear(Kind::Thumb).unwrap();
    model.held.clear();
    model.check(&store, KEYS);
    assert!(dir.files("thumb-").is_empty());
}

#[test]
fn files_of_a_later_format_are_left_alone() {
    let dir = Folder::new("later");
    let options = options(NO_LIMIT, 1 << 10);
    let mut model = Model::default();
    let store = open(&dir, &options);
    model.put(&store, Kind::Thumb, 1, 100, Class::Rest).unwrap();
    drop(store);
    let index = &dir.files("index-")[0];
    let mut bytes = std::fs::read(index).unwrap();
    bytes[8] += 1;
    let sum = super::format::checksum(&bytes[..INDEX_HEADER - 8]);
    bytes[INDEX_HEADER - 8..INDEX_HEADER].copy_from_slice(&sum.to_le_bytes());
    std::fs::write(index, &bytes).unwrap();
    assert!(matches!(PackStore::open(&dir.0, &options), Err(OpenError::Newer)));
    assert_eq!(std::fs::read(index).unwrap(), bytes);
}

#[test]
fn moved_pictures_do_not_mix_with_new_ones() {
    let dir = Folder::new("roles");
    let options = options(NO_LIMIT, 4 << 10);
    let store = open(&dir, &options);
    let mut model = Model::default();
    for n in 0..40 {
        model.put(&store, Kind::Thumb, n, 400, Class::Rest).unwrap();
    }
    for n in (0..40).filter(|n| n % 2 == 0) {
        model.remove(&store, Kind::Thumb, n).unwrap();
    }
    store.set_class(Kind::Thumb, &[key(1)], Class::Keep);
    assert!(store.tidy(1 << 10).unwrap().moved > 0);
    let packs = [Role::New, Role::Moved].map(|role| store.writer().open[0][role as usize].as_ref().unwrap().slot);
    assert_ne!(packs[0], packs[1]);
    assert_eq!(store.room(Kind::Thumb, Class::Rest).lower, 0);
    assert!(matches!(store.room(Kind::Thumb, Class::Run), Room { lower, .. } if lower == store.stats(Kind::Thumb).bytes));
    // moved ones take the class with them that they have now
    tidy_all(&store);
    drop(store);
    dir.lose_index();
    let store = open(&dir, &options);
    assert_eq!(store.info(Kind::Thumb, key(1)).map(|i| i.class), Some(Class::Keep));
}

#[test]
fn the_index_finds_what_a_map_finds_and_stays_small() {
    let (table, mut dice) = (Table::new(), Dice(3));
    let mut model: HashMap<u128, Held> = HashMap::new();
    // (keys that differ in a few low or high bits only: a caller's need not be hashes)
    let key = |n: u64| if n.is_multiple_of(2) { u128::from(n) } else { u128::from(n) << 100 };
    for turn in 0..400_000u32 {
        // grows to some 60,000 entries and shrinks again
        let n = dice.below(100_000);
        let grow = if turn < 200_000 { 8 } else { 3 };
        if dice.below(10) < grow {
            let held = Held { offset: turn, len: turn % 999 + 1, width: 3, height: 4, slot: 5, used: 6, class: dice.class() };
            assert_eq!(table.put(key(n), held).unwrap(), model.insert(key(n), held));
        } else {
            assert_eq!(table.take(key(n), |_| true), model.remove(&key(n)));
        }
        if turn == 200_000 {
            assert!(table.memory() < model.len() * 40, "{} bytes for {}", table.memory(), model.len());
        }
    }
    assert!((0..100_000).all(|n| table.get(key(n)) == model.get(&key(n)).copied()));
    assert_eq!(table.bytes(), model.values().map(Held::size).sum::<u64>());
    let seen = Mutex::new(0);
    table.visit(|k, held| {
        assert_eq!(model.get(&k), Some(held));
        *seen.lock().unwrap() += 1;
    });
    assert_eq!(*seen.lock().unwrap(), model.len());
}

fn names(files: &[PathBuf]) -> Vec<String> {
    files.iter().filter_map(|f| Some(f.file_name()?.to_str()?.to_owned())).collect()
}

/// Wherever a kill or a power cut ends the last write, what was there before is there, and what is put afterwards stays.
#[test]
fn a_write_cut_short_at_any_byte_costs_that_picture_and_no_other() {
    let options = options(NO_LIMIT, 1 << 20);
    let dir = Folder::new("cut");
    let store = open(&dir, &options);
    let mut before = Model::default();
    (0..3).for_each(|n| before.put(&store, Kind::Thumb, n, 40, Class::Rest).unwrap());
    store.flush().unwrap();
    let file = dir.files("thumb-").remove(0);
    let start = file.metadata().unwrap().len() as usize;
    before.put(&store, Kind::Thumb, 3, 90, Class::Rest).unwrap();
    // (what the files are if the process ends here, or if the index file was brought up to date first)
    let killed = dir.copy();
    drop(store);
    let closed = dir.copy();
    let whole = std::fs::read(&file).unwrap();
    before.held.remove(&(Kind::Thumb, 3));
    for cut in start..whole.len() {
        for (files, zeros) in [(&killed, false), (&killed, true), (&closed, false), (&closed, true)] {
            dir.put_back(files);
            let mut bytes = whole[..cut].to_vec();
            if zeros {
                bytes.resize(whole.len(), 0);
            }
            std::fs::write(&file, bytes).unwrap();
            let mut model = Model { held: before.held.clone(), editions: 10 };
            // (the later sessions go by the index file of the first)
            for session in 0..4 {
                let (outside, day) = world(Faulty::after(Trouble::Killed, i64::MAX));
                let store = PackStore::open_in(outside, &dir.0, &options).unwrap();
                day.fetch_add(session, Ordering::Relaxed);
                assert!(session == 0 || !store.contains(Kind::Thumb, key(3)), "once it was found to be bad, that is known");
                model.put(&store, Kind::Thumb, 10 + u64::from(session), 10, Class::Rest).unwrap();
                assert!(!model.has(&store, Kind::Thumb, 3), "cut at {cut}");
                model.check(&store, 4);
                tidy_all(&store);
            }
            dir.lose_index();
            let store = open(&dir, &options);
            assert!(!model.has(&store, Kind::Thumb, 3), "cut at {cut}");
            model.check(&store, 20);
        }
    }
}

#[test]
fn rubbish_at_the_end_of_a_pack_is_cut_off_once() {
    let dir = Folder::new("rubbish");
    let options = options(NO_LIMIT, 1 << 10);
    let mut model = Model::default();
    let store = open(&dir, &options);
    (0..20).for_each(|n| model.put(&store, Kind::Thumb, n, 300, Class::Rest).unwrap());
    drop(store);
    // (a pack that is full, and not written to any more)
    let first = &dir.files("thumb-")[0];
    let whole = std::fs::read(first).unwrap();
    std::fs::write(first, [whole.as_slice(), &[7; 100]].concat()).unwrap();
    // (and an index file that was never finished)
    std::fs::write(dir.0.join("index-00000099.tmp"), "x").unwrap();
    model.check(&open(&dir, &options), KEYS);
    assert!(std::fs::read(first).unwrap() == whole);
    assert!(!dir.0.join("index-00000099.tmp").exists());
    let index = names(&dir.files("index-"));
    model.check(&open(&dir, &options), KEYS);
    assert_eq!(names(&dir.files("index-")), index, "nothing was found that the index file did not know");
}

#[test]
fn pictures_whose_pack_was_deleted_are_not_said_to_be_there() {
    let dir = Folder::new("deleted");
    let options = options(NO_LIMIT, 2 << 10);
    let mut model = Model::default();
    let store = open(&dir, &options);
    (0..30).for_each(|n| model.put(&store, Kind::Cull, n, 300, Class::Run).unwrap());
    drop(store);
    let store = open(&dir, &options);
    let gone = dir.files("cull-").remove(1);
    std::fs::remove_file(gone).unwrap();
    let lost: Vec<u64> = (0..30).filter(|n| !model.has(&store, Kind::Cull, *n)).collect();
    assert!((1..10).contains(&lost.len()), "{lost:?}");
    assert!(lost.iter().all(|n| !store.contains(Kind::Cull, key(*n))), "so that they are made again");
    lost.iter().for_each(|n| model.put(&store, Kind::Cull, *n, 200, Class::Run).unwrap());
    model.check(&store, KEYS);
    tidy_all(&store);
    drop(store);
    // now all of them, also the one that is being written to
    let store = open(&dir, &options);
    dir.files("cull-").iter().for_each(|f| std::fs::remove_file(f).unwrap());
    assert!(!(0..30).any(|n| model.has(&store, Kind::Cull, n) || store.contains(Kind::Cull, key(n))));
    (0..30).for_each(|n| model.put(&store, Kind::Cull, n, 200, Class::Run).unwrap());
    tidy_all(&store);
    model.check(&store, KEYS);
    drop(store);
    model.check(&open(&dir, &options), KEYS);
    // nothing is added to a deleted file, however little was in it
    let (dir, mut model) = (Folder::new("deleted-small"), Model::default());
    let store = open(&dir, &options);
    model.put(&store, Kind::Cull, 1, 10, Class::Run).unwrap();
    let store = drop_and_open(store, &dir, &options);
    std::fs::remove_file(&dir.files("cull-")[0]).unwrap();
    assert!(!model.has(&store, Kind::Cull, 1));
    model.put(&store, Kind::Cull, 1, 10, Class::Run).unwrap();
    model.check(&drop_and_open(store, &dir, &options), KEYS);
}

#[test]
fn a_folder_that_is_away_for_a_moment_costs_nothing() {
    let (dir, other) = (Folder::new("away"), Folder::new("away-other"));
    let options = options(NO_LIMIT, 2 << 10);
    let (mut model, mut others) = (Model::default(), Model { editions: 1000, ..Model::default() });
    let store = open(&dir, &options);
    (0..30).for_each(|n| model.put(&store, Kind::Cull, n, 300, Class::Run).unwrap());
    drop(store);
    let store = open(&other, &options);
    (0..30).for_each(|n| others.put(&store, Kind::Cull, 29 - n, 280, Class::Run).unwrap());
    drop(store);
    let store = open(&dir, &options);
    let is_open = Arc::new(AtomicBool::new(true));
    let gate = is_open.clone();
    store.set_gate(Arc::new(move || gate.load(Ordering::Relaxed)));
    // unplugged: nothing is there
    let aside = dir.0.with_extension("aside");
    std::fs::rename(&dir.0, &aside).unwrap();
    assert!((0..30).all(|n| store.get(Kind::Cull, key(n)).is_none()));
    // then another drive is at the same path, with files of the same names
    is_open.store(false, Ordering::Relaxed);
    std::fs::rename(&other.0, &dir.0).unwrap();
    assert!(!(0..30).any(|n| model.has(&store, Kind::Cull, n)));
    std::fs::rename(&dir.0, &other.0).unwrap();
    std::fs::rename(&aside, &dir.0).unwrap();
    is_open.store(true, Ordering::Relaxed);
    model.check(&store, KEYS);
    drop(store);
    model.check(&open(&dir, &options), KEYS);
    others.check(&open(&other, &options), KEYS);
}

#[test]
fn exact_resident_read_never_follows_a_replacement_or_foreign_receipt() {
    let dir = Folder::new("exact-resident-read");
    let other = Folder::new("exact-resident-foreign");
    let opts = options(NO_LIMIT, 1 << 20);
    let store = open(&dir, &opts);
    let foreign = open(&other, &opts);
    let key = Hash128(17);
    let first = store.put_with_witness(Kind::Cull, key, (2, 2), b"old", Class::Keep).unwrap().unwrap();
    foreign.put(Kind::Cull, key, (2, 2), b"old", Class::Keep).unwrap();
    assert!(foreign.read_exact_resident(&first).is_none());
    let read = store.read_exact_resident(&first).unwrap();
    assert_eq!((read.width, read.height, read.bytes()), (2, 2, &b"old"[..]));
    store.remove(Kind::Cull, &[key]).unwrap();
    assert!(store.read_exact_resident(&first).is_none());
    let second = store.put_with_witness(Kind::Cull, key, (2, 2), b"new", Class::Keep).unwrap().unwrap();
    assert!(store.read_exact_resident(&first).is_none(), "same key and dimensions cannot move the old reader");
    assert_eq!(store.read_exact_resident(&second).unwrap().bytes(), b"new");
}

#[test]
fn a_kept_record_with_failed_index_bookkeeping_is_not_a_semantic_receipt() {
    // Each put adds one waiting index row. The 512th writes the index;
    // one permitted operation after arming the fault is the record append.
    // A large pack/budget ensures no close, rollover or eviction on that put.
    for wants_witness in [false, true] {
        let dir = Folder::new("failed-semantic-bookkeeping");
        let opts = options(NO_LIMIT, 1 << 20);
        let faulty = Faulty::after(Trouble::Once, i64::MAX);
        let store = PackStore::open_in(world(faulty.clone()).0, &dir.0, &opts).unwrap();
        for n in 0..510 {
            store.put(Kind::Cull, Hash128(n), (1, 1), b"x", Class::Keep).unwrap();
        }
        let good_key = Hash128(510);
        let good = store.put_with_witness(Kind::Cull, good_key, (1, 1), b"x", Class::Keep).unwrap().unwrap();
        assert!(store.resident_witness(Kind::Cull, good_key).is_some_and(|now| good.same(&now)));
        faulty.left.store(1, Ordering::Relaxed);
        let failed_key = Hash128(511);
        if wants_witness {
            let receipt = store.put_with_witness(Kind::Cull, failed_key, (1, 1), b"x", Class::Keep).unwrap();
            assert!(receipt.is_none(), "failed bookkeeping must not issue semantic authority");
        } else {
            // Preserve legacy behavior: the picture was kept despite the
            // later indexing error, which is separately reported by access.
            store.put(Kind::Cull, failed_key, (1, 1), b"x", Class::Keep).unwrap();
        }
        assert!(faulty.hit(), "fault must occur during the index write");
        assert!(matches!(store.access(), Access::ReadOnly(Why::Failed(_))));
        assert!(store.resident_witness(Kind::Cull, failed_key).is_some(), "record itself was resident");
        assert!(store.get(Kind::Cull, failed_key).is_some(), "legacy kept record remains readable");
    }
}

#[test]
fn a_put_that_fails_drops_nothing() {
    let dir = Folder::new("failed-put");
    let options = options(100 << 10, 8 << 10);
    let faulty = Faulty::after(Trouble::Full, i64::MAX);
    let store = PackStore::open_in(world(faulty.clone()).0, &dir.0, &options).unwrap();
    let mut model = Model::default();
    for n in 0..82 {
        model.put(&store, Kind::Cull, n, 1000, Class::Rest).unwrap();
    }
    assert!(store.room(Kind::Cull, Class::Rest).free < 5000);
    faulty.left.store(0, Ordering::Relaxed);
    assert_eq!(model.put(&store, Kind::Cull, 100, 5000, Class::Run), Err(PackError::ReadOnly(Why::DiskFull)));
    model.check(&store, 101);
    // a smaller budget makes room on the full disk, and then it goes on
    store.set_budget(Kind::Cull, 50 << 10);
    assert!(store.tidy(1).unwrap().freed > 0);
    assert_eq!(store.access(), Access::ReadWrite);
}

#[cfg(unix)]
#[test]
fn a_pack_that_cannot_be_read_is_left_alone() {
    let dir = Folder::new("unreadable");
    let options = options(NO_LIMIT, 2 << 10);
    let mut model = Model::default();
    let store = open(&dir, &options);
    (0..30).for_each(|n| model.put(&store, Kind::Thumb, n, 300, Class::Rest).unwrap());
    (0..30).filter(|n| n % 2 == 0).for_each(|n| model.remove(&store, Kind::Thumb, n).unwrap());
    let store = drop_and_open(store, &dir, &options);
    // (reading a folder like a file gives an error, as a bad disk does)
    let (bad, aside) = (dir.files("thumb-").remove(1), dir.0.join("aside"));
    std::fs::rename(&bad, &aside).unwrap();
    std::fs::create_dir(&bad).unwrap();
    assert!((0..30).any(|n| store.contains(Kind::Thumb, key(n)) && !model.has(&store, Kind::Thumb, n)));
    assert!(tidy_all(&store).freed > 0, "the others are tidied");
    std::fs::remove_dir(&bad).unwrap();
    std::fs::rename(&aside, &bad).unwrap();
    model.check(&drop_and_open(store, &dir, &options), KEYS);
}

#[test]
fn a_full_store_drops_no_more_than_it_has_to() {
    let dir = Folder::new("sparing");
    let store = open(&dir, &options(256 << 10, 1 << 20));
    let mut model = Model::default();
    let fill = |model: &mut Model, class, from: u64| {
        let mut n = from;
        while store.room(Kind::Cull, class).free > 1100 {
            model.put(&store, Kind::Cull, n, 1000, class).unwrap();
            n += 1;
        }
    };
    model.put(&store, Kind::Cull, 0, 1000, Class::Rest).unwrap();
    fill(&mut model, Class::Keep, 1);
    // the place of the one that matters least is enough
    model.put(&store, Kind::Cull, 1000, 1000, Class::Run).unwrap();
    assert!(!store.contains(Kind::Cull, key(0)));
    model.held.remove(&(Kind::Cull, 0));
    model.check(&store, 1001);
    // one that takes its own place needs no other, whatever it is worth now
    model.put(&store, Kind::Cull, 1000, 1000, Class::Rest).unwrap();
    model.check(&store, 1001);
}

#[test]
fn a_clock_that_was_wrong_once_keeps_nothing_forever() {
    let dir = Folder::new("clock");
    let (outside, day) = world(Faulty::after(Trouble::Killed, i64::MAX));
    let store = PackStore::open_in(outside, &dir.0, &options(100 << 10, 8 << 10)).unwrap();
    let mut model = Model::default();
    let today = day.swap(40_000, Ordering::Relaxed);
    (0..40).for_each(|n| model.put(&store, Kind::Cull, n, 1000, Class::Rest).unwrap());
    day.store(today, Ordering::Relaxed);
    (40..80).for_each(|n| model.put(&store, Kind::Cull, n, 1000, Class::Rest).unwrap());
    (100..130).for_each(|n| model.put(&store, Kind::Cull, n, 1000, Class::Rest).unwrap());
    assert!((40..80).all(|n| store.contains(Kind::Cull, key(n))), "they are the newer ones");
    assert!((0..40).any(|n| !store.contains(Kind::Cull, key(n))));
}

#[test]
fn a_pack_that_was_deleted_long_ago_brings_nothing_back() {
    let dir = Folder::new("ghost");
    let options = options(NO_LIMIT, 2 << 10);
    let mut model = Model::default();
    let store = open(&dir, &options);
    (0..20).for_each(|n| model.put(&store, Kind::Thumb, n, 300, Class::Rest).unwrap());
    store.flush().unwrap();
    let old = dir.files("thumb-").remove(0);
    let bytes = std::fs::read(&old).unwrap();
    model.remove(&store, Kind::Thumb, 0).unwrap();
    (1..20).for_each(|n| model.put(&store, Kind::Thumb, n, 200, Class::Rest).unwrap());
    tidy_all(&store);
    assert!(!old.exists());
    store.clear(Kind::Cull).unwrap(); // (writes the whole index)
    drop(store);
    // a backup or a sync program puts it back
    std::fs::write(&old, &bytes).unwrap();
    let store = open(&dir, &options);
    model.check(&store, KEYS);
    tidy_all(&store);
    assert!(!old.exists());
}

#[test]
fn a_pack_that_was_empty_at_first_is_not_taken_for_a_deleted_one() {
    let dir = Folder::new("empty");
    let options = options(NO_LIMIT, 2 << 10);
    let mut model = Model::default();
    let faulty = Faulty::after(Trouble::Once, i64::MAX);
    let store = PackStore::open_in(world(faulty.clone()).0, &dir.0, &options).unwrap();
    model.put(&store, Kind::Cull, 2, 300, Class::Rest).unwrap();
    store.flush().unwrap();
    // the pack is made, and then its first picture can't be written
    faulty.left.store(2, Ordering::Relaxed);
    assert!(model.put(&store, Kind::Thumb, 1, 300, Class::Rest).is_err());
    assert_eq!(dir.files("thumb-").len(), 1);
    store.resume();
    let empty = dir.copy();
    for killed_before in [false, true] {
        let mut model = Model { held: model.held.clone(), editions: 10 };
        let again = killed_before.then(|| {
            dir.put_back(&empty);
            open(&dir, &options)
        });
        let store = again.as_ref().unwrap_or(&store);
        // the index file learns of later packs, and of this one only that it is there
        model.put(store, Kind::Cull, 1, 300, Class::Rest).unwrap();
        store.flush().unwrap();
        model.put(store, Kind::Thumb, 1, 200, Class::Rest).unwrap();
        let killed = dir.copy();
        store.close();
        dir.put_back(&killed);
        model.check(&open(&dir, &options), KEYS);
    }
}

/// The real disk, but at a power cut it only has what was synced for certain.
#[cfg(unix)]
#[derive(Default)]
struct Unplugged {
    /// Bytes of each file (by its number) that would survive.
    safe: Mutex<HashMap<u64, u64>>,
    off: AtomicBool,
}

#[cfg(unix)]
impl Unplugged {
    fn number(file: &File) -> u64 {
        std::os::unix::fs::MetadataExt::ino(&file.metadata().unwrap())
    }

    fn on(&self) -> io::Result<()> {
        if self.off.load(Ordering::Relaxed) { Err(io::Error::other("no power")) } else { Ok(()) }
    }

    /// Lose some of what was not synced: the end is missing, or was never written.
    fn cut(&self, dir: &Folder, dice: &mut Dice) {
        let safe = self.safe.lock().unwrap();
        for path in dir.files("") {
            let file = File::options().read(true).write(true).open(path).unwrap();
            let len = file.metadata().unwrap().len();
            let Some(safe) = safe.get(&Self::number(&file)).filter(|safe| **safe < len) else { continue };
            file.set_len(safe + dice.below(len - safe)).unwrap();
            if dice.below(2) == 0 {
                file.set_len(len).unwrap();
            }
        }
    }
}

#[cfg(unix)]
impl Files for Unplugged {
    fn create(&self, path: &Path) -> io::Result<File> {
        self.on()?;
        let file = RealFiles.create(path)?;
        self.safe.lock().unwrap().insert(Self::number(&file), 0);
        Ok(file)
    }
    fn write_at(&self, file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
        self.on()?;
        self.safe.lock().unwrap().entry(Self::number(file)).or_insert(at);
        RealFiles.write_at(file, bytes, at)
    }
    fn set_len(&self, file: &File, len: u64) -> io::Result<()> {
        self.on()?;
        RealFiles.set_len(file, len)
    }
    fn sync(&self, file: &File) -> io::Result<()> {
        self.on()?;
        self.safe.lock().unwrap().insert(Self::number(file), file.metadata()?.len());
        Ok(())
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.on()?;
        RealFiles.rename(from, to)
    }
    fn remove(&self, path: &Path) -> io::Result<()> {
        self.on()?;
        RealFiles.remove(path)
    }
}

#[cfg(unix)]
#[test]
fn a_power_cut_during_upkeep_loses_no_picture_that_was_safe_before() {
    let options = options(NO_LIMIT, 4 << 10);
    let mut deleted = 0;
    for seed in 0..100 {
        let dir = Folder::new("power");
        let (mut dice, mut model) = (Dice(seed), Model::default());
        let store = open(&dir, &options);
        for n in 0..KEYS {
            model.put(&store, Kind::Thumb, n, 100 + dice.below(500) as usize, Class::Rest).unwrap();
        }
        drop(store);
        let files = Arc::new(Unplugged::default());
        let store = PackStore::open_in(world(files.clone()).0, &dir.0, &options).unwrap();
        for n in (0..KEYS).filter(|n| n % 3 != 0) {
            model.remove(&store, Kind::Thumb, n).unwrap();
        }
        let packs = dir.files("thumb-");
        for _ in 0..dice.below(60) {
            store.tidy(1 + dice.below(1500) as usize).unwrap();
        }
        deleted += packs.iter().filter(|p| !p.exists()).count();
        files.off.store(true, Ordering::Relaxed);
        drop(store);
        files.cut(&dir, &mut dice);
        let store = open(&dir, &options);
        let lost: Vec<u64> = (0..KEYS).filter(|n| n % 3 == 0 && !model.has(&store, Kind::Thumb, *n)).collect();
        assert!(lost.is_empty(), "{lost:?} of {seed}");
    }
    assert!(deleted > 100);
}

/// A folder put together from backups of several days, or of two libraries.
#[test]
fn an_index_and_packs_that_do_not_belong_together_never_give_a_wrong_picture() {
    let options = options(NO_LIMIT, 3 << 10);
    let mut misled = 0;
    for seed in 0..60 {
        let dir = Folder::new("mixed");
        let mut dice = Dice(seed);
        let mut model = Model::default();
        let mut days = Vec::new();
        for day in 0..6 {
            let store = open(&dir, &options);
            // (these all have one size, so that a place that is told wrong is most likely that of another picture)
            for _ in 0..80 {
                model.put(&store, Kind::Cull, dice.below(KEYS), 200, Class::Rest).unwrap();
            }
            for _ in 0..40 {
                step(&mut dice, &store, &mut model).unwrap();
            }
            drop(store);
            days.push(dir.copy());
            if day == 2 && seed % 2 == 0 {
                // from here on it is another library, whose files have the same names
                dir.put_back([]);
                model.held.clear();
            }
        }
        let is_index = |f: &&(PathBuf, Vec<u8>)| f.0.extension().is_some_and(|e| e == "lcidx");
        let [index, packs, more] = [0; 3].map(|_| &days[dice.below(6) as usize]);
        dir.put_back(more.iter().chain(packs).filter(|f| !is_index(f)).chain(index.iter().filter(is_index)));
        let store = open(&dir, &options);
        for (kind, n) in Kind::ALL.iter().flat_map(|k| (0..KEYS).map(move |n| (*k, n))) {
            if let Some(p) = store.get(kind, key(n)) {
                assert!((0..=model.editions).any(|e| p.bytes() == picture(key(n), e, p.bytes().len())), "{kind:?} {n} is another one");
            }
        }
        misled += store.counters().damaged;
        // and the store works
        let mut model = Model { editions: 1000, ..Default::default() };
        for (kind, n) in Kind::ALL.iter().flat_map(|k| (0..KEYS).map(move |n| (*k, n))) {
            model.put(&store, kind, n, 200, Class::Run).unwrap();
        }
        tidy_all(&store);
        model.check(&store, KEYS);
        assert_eq!(dir.pack_bytes(), Kind::ALL.iter().map(|k| store.stats(*k).on_disk).sum::<u64>());
        model.check(&drop_and_open(store, &dir, &options), KEYS);
    }
    assert!(misled > 100);
}

#[test]
fn only_so_many_packs_are_open_at_a_time() {
    let dir = Folder::new("handles");
    let options = options(NO_LIMIT, 1);
    let mut model = Model::default();
    let store = open(&dir, &options);
    let many = MAX_OPEN as u64 * 2;
    (0..many).for_each(|n| model.put(&store, Kind::Thumb, n, 10, Class::Rest).unwrap());
    assert_eq!(dir.files("thumb-").len(), MAX_OPEN * 2);
    model.check(&store, many);
    let open = store.packs_of(Kind::Thumb).iter().filter(|(_, p)| p.file.lock().unwrap().is_some()).count();
    assert!(open <= MAX_OPEN, "{open}");
}

// An opaque location never mistakes a same-dimension replacement or a
// different open pack instance for the original; class touches aren't pixels.
#[test]
fn semantic_resident_witness_does_not_follow_replacement_or_reopen() {
    let folder = Folder::new("resident-witness");
    let opt = options(NO_LIMIT, 1 << 20);
    let k = Hash128(143);
    let pack = PackStore::open(&folder.0, &opt).unwrap();
    assert!(pack.resident_witness(Kind::Cull, k).is_none());
    let first = pack.put_with_witness(Kind::Cull, k, (20, 10), &[11; 25], Class::Keep).unwrap().unwrap();
    assert_eq!(first.dimensions(), (20, 10));
    assert_eq!(first.bytes(), 25);
    pack.set_class(Kind::Cull, &[k], Class::Run);
    let now = pack.resident_witness(Kind::Cull, k).unwrap();
    assert!(first.same(&now));
    assert!(first.is_current(&pack));
    let second = pack.put_with_witness(Kind::Cull, k, (20, 10), &[22; 25], Class::Keep).unwrap().unwrap();
    assert!(!first.same(&second));
    assert!(!first.is_current(&pack));
    assert!(!now.is_current(&pack));
    assert!(second.is_current(&pack));
    drop(pack);
    let pack = PackStore::open(&folder.0, &opt).unwrap();
    let reopened = pack.resident_witness(Kind::Cull, k).unwrap();
    assert!(!second.same(&reopened));
}
