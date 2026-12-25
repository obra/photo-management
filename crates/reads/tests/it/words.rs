use crate::synth::Shot;
use crate::{LANDSCAPE, each, painted};
use lightcraft_reads::words::{self, About};
use lightcraft_reads::{Best, Cue, Gap, Issue, Level, Reason, Version, measure, verdict};

#[test]
fn a_verdict_reads_as_a_sentence_without_the_machines_numbers() {
    let frames = each(4, |i| measure(&Shot { seed: i, ..Shot::default().softer(if i == 1 { 0.0 } else { 1.6 }) }.take(painted(LANDSCAPE)).input()));
    let mut v = verdict(&frames.iter().collect::<Vec<_>>());
    let line = words::verdict(&v);
    assert_eq!(line.to_string(), "Sharper than the other 3");
    // A translation may put the number elsewhere.
    assert_eq!(line.fill("{n} andere sind weicher"), "3 andere sind weicher");
    assert_eq!([0, 1].map(|i| words::standing(&v, i)), ["Soft", "Best"]);
    assert_eq!(words::standing(&v, 99), words::gap(Gap::NoRead));

    let mut reasons = vec![
        Reason::Sharper { percent: Some(40), over: 1 },
        Reason::TooClose { tied: 2 },
        Reason::FocusMoved { tied: 2 },
        Reason::NotAlike { tied: 0 },
        Reason::NotAlike { tied: 2 },
        Reason::NoDetail,
        Reason::Bracket,
        Reason::StillReading { read: 0, of: 4 },
        Reason::StillReading { read: 2, of: 4 },
        Reason::OnlyOneRead,
        Reason::OthersHaveIssues { issue: None, over: 3 },
    ];
    reasons.extend(Issue::ALL.map(|i| Reason::OthersHaveIssues { issue: Some(i), over: 3 }));
    for reason in reasons {
        v.reason = reason;
        let text = words::verdict(&v).to_string();
        assert!(words::all().contains(&words::verdict(&v).text), "{reason:?} is missing from the list to translate");
        assert!(!text.contains(['{', '}', '%', '.']) && text.starts_with(|c: char| c.is_uppercase() || c.is_ascii_digit()), "{reason:?}: {text}");
    }
    v.best = Best::Tied(vec![0, 1]);
    assert_eq!(words::standing(&v, 1), "Tied");
}

#[test]
fn guesses_are_worded_as_guesses() {
    assert!(words::issue(Issue::EyesClosed).contains("may"));
    assert!(words::cue(About::Eyes, Cue::is(Level::Poor)).contains("may"));
    assert_eq!(words::cue(About::Eyes, Cue::none(Gap::TurnedAway)), words::gap(Gap::TurnedAway));
    assert!(words::BIGGER_SMILE.contains("May"));
    assert!(words::version(Version::Behind).is_some_and(|text| text.contains("may")));
}
