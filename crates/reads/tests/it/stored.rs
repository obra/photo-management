use crate::SIZE;
use crate::synth::{PLAIN, Rng, portraits};
use lightcraft_reads::{Best, Frame, Gap, Reason, Summary, VERSION, judge, verdict_stored};

fn frames() -> Vec<Frame> {
    portraits(&mut Rng::new(6), SIZE, 70.0, 3, &[PLAIN; 3])
}

fn bytes(s: &Summary) -> Vec<u8> {
    let mut out = Vec::new();
    s.write(&mut out);
    out
}

#[test]
fn reads_come_back_as_they_were_stored_and_stay_small() {
    let frames = frames();
    let mut all = Vec::new();
    frames.iter().for_each(|f| f.summary().write(&mut all));
    assert!(all.len() < 150 * frames.len(), "{} bytes", all.len());
    let mut rest = &all[..];
    for f in &frames {
        assert_eq!(Summary::read(&mut rest).expect("undamaged").as_ref(), Some(f.summary()));
    }
    assert!(rest.is_empty());
}

#[test]
fn a_read_of_another_version_is_skipped_and_the_next_one_found() {
    let frames = frames();
    let mut all = bytes(frames[0].summary());
    all[..2].copy_from_slice(&(VERSION + 1).to_le_bytes());
    all.extend(bytes(frames[1].summary()));
    let mut rest = &all[..];
    assert_eq!(Summary::read(&mut rest), Ok(None));
    assert_eq!(Summary::read(&mut rest).expect("undamaged").as_ref(), Some(frames[1].summary()));
}

#[test]
fn damaged_reads_are_refused_and_never_bring_a_verdict_down() {
    let good = bytes(frames()[0].summary());
    for end in 0..good.len() {
        assert!(Summary::read(&mut &good[..end]).is_err(), "cut at {end}");
    }
    let mut rng = Rng::new(1);
    let mut survivors = Vec::new();
    for _ in 0..2000 {
        let mut bad = good.clone();
        for _ in 0..1 + rng.next() % 4 {
            let at = rng.next() as usize % bad.len();
            bad[at] = rng.next() as u8;
        }
        survivors.extend(Summary::read(&mut &bad[..]).ok().flatten());
    }
    assert!(survivors.len() > 100);
    for three in survivors.chunks(3) {
        let v = verdict_stored(&three.iter().map(Some).collect::<Vec<_>>());
        assert!(v.frames.iter().flat_map(|f| f.standing).all(|s| (0.0..=1.0).contains(&s)));
    }
}

#[test]
fn nothing_is_said_before_all_frames_are_read() {
    let frames = frames();
    let v = verdict_stored(&[Some(frames[0].summary()), None, Some(frames[2].summary())]);
    assert_eq!((v.best, v.reason), (Best::Unread, Reason::StillReading { read: 2, of: 3 }));
    assert_eq!(v.frames[1].focus.gap, Some(Gap::NoRead));
    assert_eq!(judge(&[]).frames.len(), 0);
}
