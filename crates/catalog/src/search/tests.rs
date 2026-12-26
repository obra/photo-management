//! What a search text finds, says and could go on with. That a pass over the library finds what every photo asked says
//! is told in [`crate::columns`]'s tests, over random texts.

use proptest::prelude::*;

use super::*;
use crate::columns::tests::{Dice, TOKENS, library};
use crate::query::{search_tokens, token_matches};
use crate::rules::set_now;
use crate::{Album, AlbumId, Catalog, Filter, Flag, MediaKind, Op, Photo, PhotoId, Sort, Source};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// A search that was one before it could be more finds the photos it found.
    #[test]
    fn a_search_from_before_finds_the_same(seed in any::<u64>()) {
        let d = &mut Dice(seed);
        let mut c = library(d);
        // The old grammar had no concept of companions. Make the fixture genuinely
        // unpairable rather than turning linked actions off (which no longer ungroups it).
        let companions: Vec<_> = c.photos().filter(|p| c.companion_of(p.id).is_some()).map(|p| (p.id, p.file_name.clone())).collect();
        for (id, file_name) in companions {
            c.apply(Op::SetFile { id, source: Source::File { path: format!("/isolated-legacy-grammar/{}/{file_name}", id.0) }, file_name }).unwrap();
        }
        prop_assert!(c.photos().all(|p| c.companion_of(p.id).is_none()));
        for _ in 0..20 {
            // ("no label" is something to ask for now)
            let text = (0..d.roll(4)).map(|_| d.text(TOKENS)).filter(|t| t != "color:none").collect::<Vec<_>>().join(" ");
            let words: Vec<String> = search_tokens(&text).map(str::to_lowercase).collect();
            let found = |p: &&std::sync::Arc<Photo>| p.in_library() && words.iter().all(|t| token_matches(p, t, &crate::query::Hay::of(p, &c)));
            let asked: Vec<PhotoId> = c.photos().filter(found).map(|p| p.id).collect();
            prop_assert_eq!(ids(&c, &text), asked, "{:?}", text);
        }
    }

    /// Whatever is typed is read, its parts are where they say, and what it means can be said and gone on with.
    #[test]
    fn any_text_is_read(text in "[ab():\"|,.+-]{0,24}|( ?(OR|NOT|\\(|\\)|a|iso:|f:2|-|\\||camera:n|date:20|last:)){0,12}|\\PC{0,16}", cursor in 0usize..40) {
        let c = library(&mut Dice(5));
        let reading = c.read_search(&text);
        for (start, end) in reading.tokens.iter().map(|t| (t.start, t.end)).chain(reading.problems.iter().map(|p| (p.start, p.end))) {
            prop_assert!(start < end && text.get(start..end).is_some(), "{} to {} of {:?}", start, end, text);
        }
        prop_assert!(reading.tokens.is_sorted_by(|a, b| a.end <= b.start), "{:?}", reading.tokens);
        prop_assert!(!reading.description.is_empty());
        for next in c.complete_search(&text, cursor, 20) {
            prop_assert!(text.get(..next.start).is_some() && text.get(next.end..).is_some() && next.start <= next.end, "{:?} in {:?}", next, text);
        }
        ids(&c, &text);
    }
}

fn ids(c: &Catalog, text: &str) -> Vec<PhotoId> {
    let mut ids = c.query(&Filter { text: text.into(), ..Default::default() }, &Sort::default());
    ids.sort_unstable();
    ids
}

fn found(c: &Catalog, text: &str) -> Vec<u64> {
    ids(c, text).into_iter().map(|id| id.0).collect()
}

/// Photo `n` was taken in the `n`th month of 2016, is rated `n` and is called `IMG_<n> (2).NEF`.
fn six() -> Catalog {
    let mut c = Catalog::new();
    for n in 1..=6u64 {
        let name = format!("IMG_{n} (2).NEF");
        let folder = if n < 4 { "Kites" } else { "Trips/Rome" };
        let source = Source::File { path: format!("/pics/{folder}/{name}") };
        let mut p = Photo::new(PhotoId(n), source, &name, "NEF", 6000, 4000, "2026-01-01T00:00:00");
        p.kind = MediaKind::Raw;
        p.captured = Some(format!("2016-0{n}-14T10:00:00"));
        p.rating = n.min(5) as u8;
        p.flag = [Flag::None, Flag::Pick, Flag::Reject][n as usize % 3];
        p.meta.make = "NIKON CORPORATION".into();
        p.meta.camera = if n < 6 { "NIKON D850".into() } else { "NIKON Z 8".into() };
        p.meta.iso = Some(100 << n);
        p.meta.shutter = format!("1/{}", 60 * n);
        p.meta.keywords = if n % 2 == 0 { vec!["birds|red kite".into()] } else { vec!["travel".into()] };
        p.meta.caption = format!("Portland, or {}", ["one", "two", "three", "four", "five", "six"][n as usize - 1]);
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    c.apply(Op::AddAlbum { album: Album { photos: vec![PhotoId(2), PhotoId(5)], ..Album::new(AlbumId(1), "Best of 2016") } }).unwrap();
    c
}

#[test]
fn words_are_joined_as_they_are_written() {
    let c = six();
    // "and" binds tighter than OR, and - and NOT tighter than both
    assert_eq!(found(&c, "one OR two four"), [1]);
    assert_eq!(found(&c, "one OR caption:two rating:2"), [1, 2]);
    assert_eq!(found(&c, "(one OR two) rating:2"), [2]);
    assert_eq!(found(&c, "one | two | three"), [1, 2, 3]);
    assert_eq!(found(&c, "-one NOT two"), [3, 4, 5, 6]);
    assert_eq!(found(&c, "-(one OR two)"), [3, 4, 5, 6]);
    assert_eq!(found(&c, "NOT (rating:1 OR (rating:2 OR rating:3))"), [4, 5, 6]);
    assert_eq!(found(&c, "one AND portland"), [1]);
    assert_eq!(found(&c, "(rating:5 camera:z"), [6], "a group that is still being typed");
}

/// Names and texts that have in them what could be an operator.
#[test]
fn what_only_looks_like_an_operator_is_text() {
    let c = six();
    assert_eq!(found(&c, "img_3 (2)"), [3]);
    assert_eq!(found(&c, "\"IMG_3 (2)\""), [3]);
    assert_eq!(found(&c, "\"img_3 (2)\" OR one"), [1, 3]);
    assert_eq!(found(&c, "Portland OR").len(), 6);
    assert_eq!(found(&c, "OR two"), [2]);
    assert_eq!(found(&c, "one or two"), [0u64; 0], "in small letters it is a word");
    assert_eq!(found(&c, "\"-one\""), [0u64; 0]);
}

#[test]
fn fields_take_ranges_lists_and_dates() {
    set_now(Some("2016-06-20T10:00:00".into()));
    let c = six();
    for (text, want) in [
        ("rating:4+", vec![4, 5, 6]),
        ("rating:2..3", vec![2, 3]),
        ("rating:1,4", vec![1, 4]),
        ("iso:800..1600", vec![3, 4]),
        ("iso:..400", vec![1, 2]),
        ("shutter:1/125", vec![2]),
        ("shutter:1/250..1/100", vec![2, 3, 4]),
        ("date:2016-02..2016-03", vec![2, 3]),
        ("date:2016-03..2016-02", vec![2, 3]),
        ("from:2016-05", vec![5, 6]),
        ("to:2016-02-13", vec![1]),
        ("date:2017", vec![]),
        ("last:40d", vec![5, 6]),
        ("date:last-1w", vec![6]),
        ("camera:z,d850", vec![1, 2, 3, 4, 5, 6]),
        ("keyword:\"birds|red kite\",travel -keyword:travel", vec![2, 4, 6]),
        ("folder:trips", vec![4, 5, 6]),
        ("folder:trips/rome img_4", vec![4]),
        ("album:\"best of\"", vec![2, 5]),
        ("-album:best rating:5", vec![6]),
        ("picks", vec![1, 4]),
        ("undecided", vec![3, 6]),
        ("rejects OR undecided", vec![2, 3, 5, 6]),
        ("ext:nef -kind:raw", vec![]),
        ("burst:1", vec![1, 2, 3, 4, 5, 6]),
        ("has:keywords has:gps", vec![]),
    ] {
        assert_eq!(found(&c, text), want, "{text}");
    }
}

/// A smart album can ask for an album by name without ever leading back to itself.
#[test]
fn an_album_that_asks_for_its_own_name_finds_the_others() {
    let mut c = six();
    let rules = Filter { text: "album:best".into(), ..Default::default() };
    c.apply(Op::AddAlbum { album: Album { smart: Some(Box::new(rules)), ..Album::new(AlbumId(2), "Best again") } }).unwrap();
    assert_eq!(c.album_photos(AlbumId(2)), [PhotoId(2), PhotoId(5)]);
    let two = c.photo(PhotoId(2)).unwrap();
    assert!(c.album_contains(AlbumId(2), two));
}

#[test]
fn a_field_nobody_knows_is_a_problem_and_not_text() {
    let c = six();
    let problem = |text: &str| c.read_search(text).problems.into_iter().map(|p| (p.start, p.end, p.what)).next();
    let unknown = |name: &str, closest| Some(What::UnknownField { name: name.into(), closest });
    assert_eq!(problem("one camra:d850"), Some((4, 14, unknown("camra", Some("camera")).unwrap())));
    assert_eq!(problem("ratign:3").map(|p| p.2), unknown("ratign", Some("rating")));
    assert_eq!(problem("keywords:birds").map(|p| p.2), unknown("keywords", Some("keyword")));
    assert_eq!(problem("Notes:x").map(|p| p.2), unknown("Notes", None));
    assert!(found(&c, "camra:d850 OR one").is_empty(), "a search with a problem finds nothing");
    assert!(matches!(problem("rating:good"), Some((_, _, What::BadValue { field: "rating", .. }))));
    assert!(matches!(problem("one rating:"), Some((4, 11, What::NoValue { field: "rating", .. }))));
    for text in ["10:30", "re:", "http://x.org/a", "c:\\pics", "\"camra:d850\"", "camera:", "date:"] {
        assert_eq!(problem(text), None, "{text}");
    }
}

#[test]
fn a_search_is_said_in_words() {
    let c = six();
    for (text, words) in [
        ("", "All photos"),
        ("picks date:2016 camera:d850", "Picks from 2016 taken with a Nikon D850"),
        ("kite", "Photos matching “kite”"),
        ("undecided 2016 rome", "Undecided photos matching “2016” and “rome”"),
        ("rating:3+ date:2016-05..2016-08", "Photos rated 3 or more from May 2016 to August 2016"),
        ("picks OR rejects", "Picks or rejects"),
        ("-keyword:travel iso:3200+", "Photos without the keyword “travel” at ISO 3200 or more"),
        ("raws", "Photos matching “raws”"),
        ("kind:raw (rating:5 OR has:gps)", "Raws (rated 5 or with a place on the map)"),
        ("camera:nikon", "Photos taken with a camera called “nikon”"),
        (
            "album:best burst:10+ -picks last:30d",
            "Photos in an album called “best”, in stacks of 10 or more, that are not picks and from the last 30 days",
        ),
    ] {
        assert_eq!(c.read_search(text).description, words, "{text}");
    }
    let tokens: Vec<_> = c.read_search("picks -camera:z").tokens.into_iter().map(|t| (t.start, t.end, t.negated, t.means)).collect();
    assert_eq!(tokens, [(0, 5, false, "picks".to_string()), (6, 15, true, "not taken with a Nikon Z 8".to_string())]);
}

#[test]
fn a_word_goes_on_with_what_the_library_has() {
    let c = six();
    let next = |text: &str| -> Vec<(String, Option<usize>)> {
        c.complete_search(text, text.len(), 5).into_iter().map(|n| (format!("{}{}{}", &text[..n.start], n.insert, &text[n.end..]), n.count)).collect()
    };
    let one = |text: &str, count| (text.to_string(), count);
    assert_eq!(next("one cam"), [one("one camera:", None)]);
    assert_eq!(next("camera:"), [one("camera:\"NIKON D850\"", Some(5)), one("camera:\"NIKON Z 8\"", Some(1))]);
    assert_eq!(next("-camera:z"), [one("-camera:\"NIKON Z 8\"", Some(1))]);
    assert_eq!(next("pic")[0], one("picks", Some(2)));
    assert_eq!(next("(red"), [one("(keyword:\"birds|red kite\"", Some(3))], "a name the text says nothing about");
    assert_eq!(next("keyword:travel,bi"), [one("keyword:travel,\"birds|red kite\"", Some(3))]);
    assert_eq!(next("folder:ro"), [one("folder:Rome", Some(3))]);
    assert_eq!(next("date:2016-0").len(), 5);
    assert_eq!(next("album:be"), [one("album:\"Best of 2016\"", Some(2))]);
    let middle = &c.complete_search("cam:x one", 3, 5)[0];
    assert_eq!((middle.start, middle.end), (0, 5), "the whole word the cursor is in");
}

/// Texts made to go too deep or on too long are read, and found nothing worse than slow.
#[test]
fn a_hostile_text_is_only_text() {
    let c = six();
    for text in ["(".repeat(50_000), "(a OR ".repeat(20_000), "NOT ".repeat(50_000) + "one", "-(".repeat(9_000) + "rating:1", "a:".repeat(20_000)] {
        found(&c, &text);
        c.read_search(&text);
    }
    assert_eq!(found(&c, &("(".repeat(20) + "rating:1" + &")".repeat(20))), [1]);
}
