#[path = "../support/synth.rs"]
mod synth;

mod focus;
mod hostile;
mod light;
mod people;
mod scene;
mod stored;
mod words;

use std::sync::OnceLock;
use synth::{KINDS, Rng, Scene};

/// The smallest size sharpness is judged at, so that several hundred shots stay quick.
const SIZE: (usize, usize) = (1024, 480);

/// Runs `test` for `count` seeds on all cores and returns what each gave, in order.
fn each<T: Send>(count: u64, test: impl Fn(u64) -> T + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism().map_or(2, usize::from) as u64;
    let mut out: Vec<(u64, T)> = std::thread::scope(|scope| {
        let test = &test;
        let started: Vec<_> =
            (0..workers).map(|w| scope.spawn(move || (w..count).step_by(workers as usize).map(|i| (i, test(i))).collect::<Vec<_>>())).collect();
        started.into_iter().flat_map(|t| t.join().expect("a case panicked")).collect()
    });
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, t)| t).collect()
}

/// Painting a scene takes much longer than photographing it, so all tests share these: two of each kind.
static SCENES: [OnceLock<Scene>; 8] = [const { OnceLock::new() }; 8];

/// Kinds in turn: 0 and 4 are landscapes, 1 and 5 have one subject, 2 and 6 are buildings, 3 and 7 foliage.
fn painted(i: u64) -> &'static Scene {
    let n = i as usize % SCENES.len();
    SCENES[n].get_or_init(|| Scene::new(KINDS[n % KINDS.len()], SIZE, n as u64 + 77))
}

const LANDSCAPE: u64 = 0;
const FOLIAGE: u64 = 3;

/// A scene and the numbers for its shots, different for every `i`.
fn scene(i: u64) -> (&'static Scene, Rng) {
    (painted(i), Rng::new(i + 77))
}
