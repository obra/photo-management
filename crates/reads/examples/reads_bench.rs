//! How long the reads take and how often they are right, on made-up photographs with a known truth.
//!
//! `cargo run --release -p lightcraft-reads --example reads_bench [scenes] [sharpness] [looks] [faces] [picture.ppm...]`
//!
//! Without a part all three are run. With pictures (binary PPM), those are photographed instead of the made-up scenes.
#[path = "../tests/support/synth.rs"]
mod synth;

use lightcraft_reads::{
    Best, Delta, Frame, Issue, LOOK_ALIKE, Level, Softness, Summary, Version, align, apart, compare, measure, verdict, verdict_stored, words,
};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering as Order};
use std::time::Instant;
use synth::{Head, KINDS, Kind, Look, MARGIN, PLAIN, Pose, Rng, Scene, Shot, portraits};

const SIZE: (usize, usize) = (1056, 704);

/// Answers of one kind of question, and numbers of one kind.
#[derive(Default)]
struct Tally {
    answers: BTreeMap<String, BTreeMap<&'static str, usize>>,
    values: BTreeMap<String, Vec<f32>>,
}

impl Tally {
    fn note(&mut self, question: &str, answer: &'static str) {
        *self.answers.entry(question.to_owned()).or_default().entry(answer).or_default() += 1;
    }

    fn value(&mut self, name: &str, v: f32) {
        self.values.entry(name.to_owned()).or_default().push(v);
    }

    fn add(&mut self, o: Self) {
        for (q, answers) in o.answers {
            for (a, n) in answers {
                *self.answers.entry(q.clone()).or_default().entry(a).or_default() += n;
            }
        }
        for (q, v) in o.values {
            self.values.entry(q).or_default().extend(v);
        }
    }

    fn print(&mut self) {
        for (q, answers) in &self.answers {
            let all: usize = answers.values().sum();
            let parts: Vec<String> = answers.iter().map(|(a, n)| format!("{a} {:.1} %", *n as f32 * 100.0 / all as f32)).collect();
            println!("  {q:34} {all:5}   {}", parts.join("   "));
        }
        for (q, v) in &mut self.values {
            v.sort_by(f32::total_cmp);
            let at = |p: f32| v[((v.len() - 1) as f32 * p) as usize];
            println!(
                "  {q:34} {:5}   lowest {:.3}   5 % {:.3}   middle {:.3}   95 % {:.3}   highest {:.3}",
                v.len(),
                at(0.0),
                at(0.05),
                at(0.5),
                at(0.95),
                at(1.0)
            );
        }
    }
}

fn called(d: Option<Delta>, right: Ordering) -> &'static str {
    match d {
        None => "no answer",
        Some(d) if d.sharper() == right => "right",
        Some(d) if d.sharper() == Ordering::Equal => "too close",
        Some(_) => "WRONG",
    }
}

fn picked(best: &Best, right: Option<usize>) -> &'static str {
    match (best, right) {
        (Best::Unread, _) => "no answer",
        (Best::Tied(_), None) => "right",
        (Best::Tied(t), Some(r)) => {
            if t.contains(&r) {
                "too close"
            } else {
                "WRONG"
            }
        }
        (Best::Clear(i), r) => {
            if Some(*i) == r {
                "right"
            } else {
                "WRONG"
            }
        }
    }
}

fn sharpness(scene: &Scene, label: &str, rng: &mut Rng, t: &mut Tally) {
    let base = Shot::any(rng);
    let reach = 40.0;
    let equal: Vec<Frame> = (0..5).map(|_| measure(&base.again(rng, reach).take(scene).input())).collect();
    for w in equal.windows(2) {
        let d = compare(&w[0], &w[1]);
        t.note("equal, two frames", called(d, Ordering::Equal));
        t.note(&format!("equal, two frames, {label}"), called(d, Ordering::Equal));
        t.value("equal: difference", d.map_or(0.0, |d| d.detail));
    }
    let v = verdict(&equal.iter().collect::<Vec<_>>());
    t.note("equal, stack of 5", picked(&v.best, None));
    let problem = v.frames.iter().find_map(|f| f.issues.first());
    t.note("equal, stack of 5: any problem", problem.map_or("none", |i| words::issue(*i)));
    let kept: Vec<Summary> = equal.iter().map(|f| f.summary().clone()).collect();
    let v = verdict_stored(&kept.iter().map(Some).collect::<Vec<_>>());
    t.note("equal, stack of 5, stored", picked(&v.best, None));
    let noisy = measure(&Shot { grain: base.grain * 1.6, ..base }.again(rng, reach).take(scene).input());
    t.note("equal, 1.6 times the grain", called(compare(&noisy, &equal[0]), Ordering::Equal));
    for by in [0.4, 0.7, 1.0, 1.6] {
        let soft = measure(&base.softer(by).again(rng, reach).take(scene).input());
        let d = compare(&equal[0], &soft);
        t.note(&format!("softer by {by} px"), called(d, Ordering::Greater));
        if let Some(d) = d.filter(|d| d.sharper() == Ordering::Greater) {
            let name = match d.softness {
                Softness::Focus => "focus",
                Softness::Unclear => "unclear",
                Softness::Motion { .. } => "MOTION",
            };
            t.note(&format!("softer by {by} px: cause"), name);
        }
        let mut stack: Vec<&Frame> = vec![&soft, &equal[0]];
        let others: Vec<Frame> = (0..3).map(|_| measure(&base.softer(by).again(rng, reach).take(scene).input())).collect();
        stack.extend(&others);
        t.note(&format!("one sharp of 5, others {by} px"), picked(&verdict(&stack).best, Some(1)));
        let kept: Vec<Option<&Summary>> = stack.iter().map(|f| Some(f.summary())).collect();
        t.note(&format!("one sharp of 5, others {by} px, stored"), picked(&verdict_stored(&kept).best, Some(1)));
    }
    for len in [3.0, 5.0, 9.0] {
        let angle = rng.range(0.0, 180.0);
        let moved = measure(&Shot { motion: (len, angle), ..base }.again(rng, reach).take(scene).input());
        let d = compare(&equal[1], &moved);
        t.note(&format!("moved by {len} px"), called(d, Ordering::Greater));
        if let Some(d) = d.filter(|d| d.sharper() == Ordering::Greater) {
            let name = match d.softness {
                Softness::Focus => "FOCUS",
                Softness::Unclear => "unclear",
                Softness::Motion { .. } => "motion",
            };
            t.note(&format!("moved by {len} px: cause"), name);
            if let Softness::Motion { angle: found } = d.softness {
                let off = (found - angle).rem_euclid(180.0);
                t.value(&format!("moved by {len} px: degrees off"), off.min(180.0 - off));
            }
        }
        let v = verdict(&[&moved]);
        t.note(&format!("moved by {len} px: alone"), if v.frames[0].issues.contains(&Issue::CameraShake) { "said so" } else { "silent" });
    }
}

/// Sharp on the left in one frame and on the right in the other: neither is the better photo.
fn split(scene: &Scene, rng: &mut Rng, t: &mut Tally) {
    let (base, soft) = (Shot::any(rng), scene.softened(2.5));
    let mut side = |x: f32| measure(&base.again(rng, 15.0).take(&soft.clone().with(scene, (x, 0.5), (0.22, 0.4))).input());
    let v = verdict(&[&side(0.27), &side(0.73)]);
    t.note("focus left, focus right", picked(&v.best, None));
}

fn looks(scene: &Scene, other: &Scene, rng: &mut Rng, t: &mut Tally) {
    let base = Shot::any(rng);
    let (w, h) = (scene.frame.0 as f32, scene.frame.1 as f32);
    let first = measure(&base.take(scene).input());
    let hash = |f: &Frame| f.summary().look();
    let mut one = |name: &str, shot: Shot, t: &mut Tally| {
        let f = measure(&Shot { seed: rng.next(), ..shot }.take(scene).input());
        if let (Some(a), Some(b)) = (hash(&first), hash(&f)) {
            t.value(&format!("look: {name}"), apart(a, b) as f32);
            t.note(&format!("alike: {name}"), if apart(a, b) <= LOOK_ALIKE { "yes" } else { "no" });
        }
        (align(&first, &f), shot)
    };
    let shots = [
        ("saved again", Shot { quality: 60, ..base }),
        ("a stop darker", Shot { stops: -1.0, ..base }),
        ("other white balance", Shot { balance: (1.25, 0.8), ..base }),
        ("softer", base.softer(3.0)),
        ("moved 2 %", Shot { dx: w * 0.014, dy: h * -0.014, ..base }),
        ("moved 4 %", Shot { dx: w * -0.028, dy: h * 0.028, ..base }),
        ("moved 8 %", Shot { dx: w * -0.056, dy: h * 0.056, ..base }),
        ("turned 1.5 degrees", Shot { turn: 1.5, ..base }),
        ("closer by 6 %", Shot { zoom: 1.06, ..base }),
    ];
    for (name, shot) in shots {
        let (found, shot) = one(name, shot, t);
        t.note(&format!("lined up: {name}"), if found.is_some() { "yes" } else { "no" });
        if let Some(s) = found {
            let truth = (0.5 + shot.dx / w, 0.5 + shot.dy / h);
            let at = s.map(0.5, 0.5);
            t.value(&format!("lined up: {name}, px off at 2048"), ((at.0 - truth.0) * 2048.0).hypot((at.1 - truth.1) * 2048.0 * h / w));
        }
    }
    let stranger = measure(&Shot::any(rng).take(other).input());
    if let (Some(a), Some(b)) = (hash(&first), hash(&stranger)) {
        t.value("look: another scene", apart(a, b) as f32);
        t.note("alike: another scene", if apart(a, b) <= LOOK_ALIKE { "YES" } else { "no" });
    }
    t.note("lined up: another scene", if align(&first, &stranger).is_some() { "YES" } else { "no" });
}

fn faces(rng: &mut Rng, t: &mut Tally) {
    for apart in [30.0, 60.0, 110.0] {
        let people = if apart > 100.0 { 2 } else { 3 };
        let same = portraits(rng, SIZE, apart, people, &[PLAIN; 5]);
        let v = verdict(&same.iter().collect::<Vec<_>>());
        t.note(&format!("faces {apart} px, equal"), picked(&v.best, None));
        t.note(
            &format!("faces {apart} px, equal: eyes closed"),
            if v.frames.iter().any(|f| f.issues.contains(&Issue::EyesClosed)) { "WRONG" } else { "none" },
        );
        t.note(&format!("faces {apart} px, everybody found again"), if v.people.len() == people { "yes" } else { "NO" });
        t.note(&format!("faces {apart} px, equal: a best version"), if v.people.iter().any(|p| p.best.is_some()) { "WRONG" } else { "none" });
        for by in [0.7, 1.0, 1.6] {
            let one = {
                let soft = Pose { blur: by, ..PLAIN };
                portraits(rng, SIZE, apart, people, &[soft, soft, PLAIN, soft])
            };
            let v = verdict(&one.iter().collect::<Vec<_>>());
            t.note(&format!("faces {apart} px, one sharp, others {by} px"), picked(&v.best, Some(2)));
            for c in v.frames.iter().enumerate().flat_map(|(i, f)| f.faces.iter().map(move |c| (i, c))) {
                let good = matches!((c.0, c.1.version), (2, Version::Best) | (0 | 1 | 3, Version::Behind));
                t.note(
                    &format!("faces {apart} px, version, {by} px"),
                    if good {
                        "right"
                    } else if c.1.version == Version::Shared {
                        "too close"
                    } else {
                        "WRONG"
                    },
                );
            }
        }
        let blink = portraits(rng, SIZE, apart, people, &[1.0, 0.0, 0.9, 0.95, 1.0].map(|open| Pose { open, ..PLAIN }));
        let v = verdict(&blink.iter().collect::<Vec<_>>());
        for (i, f) in v.frames.iter().enumerate() {
            for c in &f.faces {
                let said = match c.eyes.level {
                    None => "silent",
                    Some(Level::Poor) => "closed",
                    Some(Level::Fair) => "narrow",
                    Some(Level::Good) => "open",
                };
                t.note(&format!("faces {apart} px, eyes {}", if i == 1 { "closed" } else { "open" }), said);
            }
        }
        let smile = portraits(rng, SIZE, apart, people, &[0.0, 0.1, 1.0, 0.0].map(|smile| Pose { smile, ..PLAIN }));
        let v = verdict(&smile.iter().collect::<Vec<_>>());
        for (i, f) in v.frames.iter().enumerate() {
            for c in &f.faces {
                t.note(
                    &format!("faces {apart} px, {}", if i == 2 { "smiling" } else { "not smiling" }),
                    if c.bigger_smile { "smile" } else { "silent" },
                );
            }
        }
    }
}

fn times() {
    let mut rng = Rng::new(2);
    let mut scene = Scene::new(Kind::Landscape, (2048, 1365), 7);
    let base = Shot::default();
    let marks: Vec<[(f32, f32); 5]> = (0..5)
        .map(|i| {
            let (x, y) = scene.place(0.1 + 0.2 * i as f32, 0.4);
            scene.face(&Head::new(90.0 * scene.finer(), 0.3, i), &Look { x, y, open: 1.0, smile: 0.0 })
        })
        .collect();
    let shots: Vec<synth::Picture> = (0..6)
        .map(|_| {
            let shot = base.again(&mut rng, 40.0);
            let mut p = shot.take(&scene);
            p.faces = marks.iter().map(|m| shot.found(&scene, m, &mut rng, 2.0)).collect();
            p
        })
        .collect();
    let best = |n: usize, f: &mut dyn FnMut()| {
        let mut all: Vec<f64> = (0..n)
            .map(|_| {
                let t = Instant::now();
                f();
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        all.sort_by(f64::total_cmp);
        (all[0], all[n / 2])
    };
    let show = |name: &str, (best, middle): (f64, f64)| println!("  {name:44} best {best:7.2} ms   middle {middle:7.2} ms");
    println!("time, 2048 x 1365, one core");
    show("measure, 5 faces", best(25, &mut || _ = std::hint::black_box(measure(&shots[0].input()))));
    let bare = base.take(&scene);
    show("measure, no faces", best(25, &mut || _ = std::hint::black_box(measure(&bare.input()))));
    let frames: Vec<Frame> = shots.iter().map(|s| measure(&s.input())).collect();
    show("line up two frames", best(50, &mut || _ = std::hint::black_box(align(&frames[0], &frames[1]))));
    show("compare two frames, lining up included", best(50, &mut || _ = std::hint::black_box(compare(&frames[0], &frames[1]))));
    let refs: Vec<&Frame> = frames.iter().collect();
    show("verdict on 6 frames", best(20, &mut || _ = std::hint::black_box(verdict(&refs))));
    let kept: Vec<Option<&Summary>> = frames.iter().map(|f| Some(f.summary())).collect();
    show("verdict on 6 stored reads", best(20, &mut || _ = std::hint::black_box(verdict_stored(&kept))));
    let mut bytes = Vec::new();
    frames[0].summary().write(&mut bytes);
    let mut plain = Vec::new();
    measure(&bare.input()).summary().write(&mut plain);
    println!("  stored: {} bytes, {} with 5 faces\n", plain.len(), bytes.len());
}

fn linear(v: u8) -> f32 {
    let v = f32::from(v) / 255.0;
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// A real picture as the scene, shot at less than a third of its size.
fn picture(path: &str) -> Option<Scene> {
    let data = std::fs::read(path).ok()?;
    let mut at = 0;
    let mut word = || {
        let from = at + data[at..].iter().position(|b| !b.is_ascii_whitespace())?;
        let to = from + data[from..].iter().position(|b| b.is_ascii_whitespace())?;
        at = to;
        std::str::from_utf8(&data[from..to]).ok().map(str::to_owned)
    };
    let (magic, w, h, _) = (word()?, word()?.parse().ok()?, word()?.parse().ok()?, word()?);
    let (w, h): (usize, usize) = (w, h);
    let rows = data.get(at + 1..)?.chunks_exact(w * 3);
    let size = |n: usize| (n as f32 / Scene::blank((1, 1), 0.0).finer() / (1.0 + 2.0 * MARGIN)) as usize;
    let mut scene = Scene::blank((size(w), size(h)), 0.0);
    for (to, from) in scene.light.chunks_exact_mut(scene.w).zip(rows) {
        for (v, p) in to.iter_mut().zip(from.chunks_exact(3)) {
            *v = 0.2126 * linear(p[0]) + 0.7152 * linear(p[1]) + 0.0722 * linear(p[2]);
        }
    }
    (magic == "P6").then_some(scene)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let count = args.iter().find_map(|v| v.parse().ok()).unwrap_or(120);
    let only = |part: &str| ["sharpness", "looks", "faces"].iter().all(|p| !args.iter().any(|a| a == p)) || args.iter().any(|a| a == part);
    let pictures: Vec<(String, Scene)> = args.iter().filter(|a| a.ends_with(".ppm")).filter_map(|p| Some((p.clone(), picture(p)?))).collect();
    times();
    let next = AtomicUsize::new(0);
    let all = Mutex::new(Tally::default());
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(2, usize::from).min(4) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Order::Relaxed);
                    if i >= count {
                        break;
                    }
                    let mut rng = Rng::new(i as u64 + 1000);
                    let mut t = Tally::default();
                    if pictures.is_empty() {
                        let kind = KINDS[i % KINDS.len()];
                        let scene = Scene::new(kind, SIZE, rng.next());
                        if only("sharpness") {
                            sharpness(&scene, &format!("{kind:?}"), &mut rng, &mut t);
                            if kind != Kind::Subject {
                                split(&scene, &mut rng, &mut t);
                            }
                        }
                        if only("looks") {
                            looks(&scene, &Scene::new(kind, SIZE, rng.next()), &mut rng, &mut t);
                        }
                        if only("faces") {
                            faces(&mut rng, &mut t);
                        }
                    } else {
                        let (name, scene) = &pictures[i % pictures.len()];
                        sharpness(scene, name.rsplit('/').next().unwrap_or(name), &mut rng, &mut t);
                        let other = &pictures[(i + 1) % pictures.len()].1;
                        if scene.frame == other.frame {
                            looks(scene, other, &mut rng, &mut t);
                        }
                    }
                    if let Ok(mut all) = all.lock() {
                        all.add(t);
                    }
                }
            });
        }
    });
    println!("{count} scenes, {} x {}", SIZE.0, SIZE.1);
    if let Ok(mut all) = all.into_inner() {
        all.print();
    }
}
