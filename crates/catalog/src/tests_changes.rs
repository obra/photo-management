//! What the catalog remembers of its latest ops is enough to follow them: a list or a count brought up to date from the
//! photos it names is the one worked out from every photo, whatever kind of op it was.

use proptest::prelude::*;
use serde_json::json;

use super::*;
use crate::tally::AlbumTally;

const PHOTOS: u64 = 10;

fn smart(id: u64, rules: serde_json::Value) -> Op {
    let rule_set = Some(serde_json::from_value(json!({"match": "any", "rules": rules})).unwrap());
    Op::AddAlbum {
        album: Album { smart: Some(Box::new(Filter { rule_set, ..Default::default() })), ..Album::new(AlbumId(id), format!("Smart {id}")) },
    }
}

/// Photos, two albums, a stack, and smart albums that ask about stacks, albums, a label by its name and photos' own facts.
fn library() -> Catalog {
    let mut c = Catalog::new();
    for i in 0..PHOTOS {
        let path = format!("/p/{}/IMG_{i}.jpg", ["a", "b"][(i % 2) as usize]);
        let mut p = Photo::new(PhotoId(i + 1), Source::File { path }, &format!("IMG_{i}.jpg"), "JPEG", 60, 40, "2026-01-01T00:00:00");
        p.captured = Some(format!("2025-0{}-01T10:00:00", 1 + i % 3));
        p.label = (i % 3 == 0).then_some(ColorLabel::Blue);
        p.meta.keywords = if i % 4 == 0 { vec!["travel|Rome".into()] } else { Vec::new() };
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    for id in [1, 2] {
        c.apply(Op::AddAlbum { album: Album { photos: ids(0b1011 << id), ..Album::new(AlbumId(id), "A") } }).unwrap();
    }
    c.apply(smart(11, json!([{"field": "stacked", "op": "is", "value": true}]))).unwrap();
    c.apply(smart(12, json!([{"field": "album", "op": "is", "value": 1}, {"field": "rating", "op": "gte", "value": 3}]))).unwrap();
    c.apply(smart(13, json!([{"field": "album", "op": "isNot", "value": 2}]))).unwrap();
    c.apply(smart(14, json!([{"field": "label", "op": "is", "value": "Sky"}]))).unwrap();
    c
}

fn ids(bits: u16) -> Vec<PhotoId> {
    (0..PHOTOS).filter(|i| bits & (1 << i) != 0).map(|i| PhotoId(i + 1)).collect()
}

/// An op of any kind that changes what is shown or counted; some of them can't be applied, and then change nothing.
fn op(c: &Catalog, kind: u8, n: u64, bits: u16, on: bool) -> Op {
    let (photo, album, stack) = (PhotoId(n % PHOTOS + 1), AlbumId(n % 3 + 1), StackId(n % 3 + 1));
    let mut order = ids(bits);
    if on {
        order.reverse();
    }
    match kind % 16 {
        0 => Op::AddStack { stack: Stack { id: stack, photos: order, collapsed: on } },
        1 => Op::RemoveStack { id: stack },
        2 => Op::SetStack { id: stack, photos: order, collapsed: on },
        3 => Op::AddAlbum { album: Album { photos: order, ..Album::new(album, "B") } },
        4 => Op::RemoveAlbum { id: album },
        5 | 6 => Op::SetAlbumPhotos { id: album, photos: order },
        7 => Op::SetAlbumPhotoOrder { id: album, order },
        8 => Op::RenameAlbum { id: album, name: format!("N{n}") },
        9 => Op::SetLabelName { label: ColorLabel::Blue, name: on.then(|| "Sky".to_string()) },
        10 => Op::SetRating { id: photo, rating: (bits % 6) as u8 },
        11 => Op::SetDeleted { id: photo, deleted: on },
        12 => Op::SetKeyword {
            path: "travel|Rome".into(),
            info: Some(keywords::KeywordInfo { synonyms: if on { vec!["Eternal City".into()] } else { Vec::new() }, ..Default::default() }),
        },
        13 => Op::SetFolderRecord { folder: "/p/a".into(), record: on.then_some(FolderRecord { label: Some(ColorLabel::Red) }) },
        14 => c.delete_permanently_ops(photo),
        // several at once, of which the last may fail: then all of it is taken back
        _ => Op::Batch {
            ops: vec![
                Op::SetAlbumPhotos { id: album, photos: order.clone() },
                Op::SetRating { id: photo, rating: (n % 6) as u8 },
                Op::SetStack { id: stack, photos: order, collapsed: on },
            ],
        },
    }
}

/// The lists that are followed: a filter in an order.
fn views() -> Vec<(Filter, Sort)> {
    let by = |key, ascending| Sort { key, ascending, ..Default::default() };
    let album = |id| Filter { album: Some(AlbumId(id)), ..Default::default() };
    vec![
        (Filter::default(), Sort::default()),
        (Filter { rating: 2, ..Default::default() }, by(SortKey::Rating, false)),
        (Filter { text: "eternal".into(), ..Default::default() }, by(SortKey::FileName, true)),
        (album(1), by(SortKey::Custom, true)),
        (album(2), by(SortKey::Custom, false)),
        (album(11), Sort::default()),
        (album(12), by(SortKey::FileName, true)),
        (album(14), Sort::default()),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn what_is_followed_is_what_every_photo_gives(steps in proptest::collection::vec((0u8..16, 0u64..30, 0u16..1024, any::<bool>()), 1..30)) {
        let mut c = library();
        let mut tally = AlbumTally::of(&c);
        let mut lists: Vec<Vec<PhotoId>> = views().iter().map(|(f, s)| c.query(f, s)).collect();
        let mut undo = Vec::new();
        for (kind, n, bits, on) in steps {
            let before = c.revision;
            let was = (c.folder_tree(), c.date_groups(), c.keywords());
            // now and then an op is taken back instead
            let next = if kind == 1 && on { undo.pop() } else { None }.unwrap_or_else(|| op(&c, kind, n, bits, on));
            if let Ok(inverse) = c.apply(next) {
                undo.push(inverse);
            }

            if !tally.update(&c) {
                tally = AlbumTally::of(&c);
            }
            let counted = AlbumTally::of(&c);
            prop_assert_eq!(tally.counts(), counted.counts());

            let touched = c.touched_since(before);
            for ((filter, sort), list) in views().iter().zip(&mut lists) {
                let whole = c.query(filter, sort);
                if let Some(touched) = &touched {
                    prop_assert_eq!(&c.follow(list, touched, filter, sort, None), &whole);
                }
                *list = whole;
            }

            // a tally the catalog says still stands does
            let changed = c.photo_aspects_since(before).unwrap();
            if !changed.any_of(Aspects::PRESENCE.with(Aspects::FILE).with(Aspects::FOLDER_RECORD)) {
                prop_assert_eq!(&c.folder_tree(), &was.0);
            }
            if !changed.any_of(Aspects::PRESENCE.with(Aspects::CAPTURED)) {
                prop_assert_eq!(&c.date_groups(), &was.1);
            }
            if !changed.any_of(Aspects::PRESENCE.with(Aspects::KEYWORDS).with(Aspects::KEYWORD_LIST)) {
                prop_assert_eq!(&c.keywords(), &was.2);
            }
        }
    }
}

/// Ops on stacks, albums and label names leave what is counted from the photos as it was, and name the photos whose
/// stack or album changed, so that a list or an album's count follows them too.
#[test]
fn ops_on_stacks_albums_and_names_leave_the_photos_tallies_standing() {
    let mut c = library();
    c.keyword_index();
    let photos = Aspects::ALL.without(Aspects::STACK.with(Aspects::ALBUM).with(Aspects::LABEL_NAME).with(Aspects::FOLDER_RECORD));
    let named = [
        (Op::AddStack { stack: Stack { id: StackId(1), photos: ids(0b111), collapsed: false } }, 0b111),
        (Op::SetStack { id: StackId(1), photos: ids(0b1101), collapsed: true }, 0b1111),
        (Op::SetAlbumPhotos { id: AlbumId(1), photos: ids(0b1011 << 1 | 1) }, 0b1),
        (Op::SetAlbumCover { id: AlbumId(1), cover: Some(PhotoId(2)) }, 0),
        (Op::RenameAlbum { id: AlbumId(1), name: "B".into() }, 0),
    ];
    for (op, touched) in named {
        let before = c.revision;
        c.apply(op.clone()).unwrap();
        assert_eq!(c.touched_since(before), Some(ids(touched)), "{op:?}");
        assert!(c.photo_aspects_since(before).is_some_and(|a| a != Aspects::NONE && !a.any_of(photos)), "{op:?}");
        assert_eq!(c.photos_changed_since(before, photos), Some(vec![]), "{op:?}");
        assert!(c.index.keywords_built(), "{op:?}: the keyword index is kept");
    }
    // a label's name can change what any photo matches, so nothing is said of the photos; their own facts stand
    let before = c.revision;
    c.apply(Op::SetLabelName { label: ColorLabel::Blue, name: Some("Sky".into()) }).unwrap();
    assert_eq!((c.touched_since(before), c.photo_aspects_since(before)), (None, Some(Aspects::LABEL_NAME)));
    assert!(c.index.keywords_built());
}

/// Stacking a whole library at once names more photos than are remembered: what is known of the photos themselves stays.
#[test]
fn more_stacks_than_are_remembered_do_not_push_out_what_changed_of_the_photos() {
    let mut c = Catalog::new();
    let count = 2 * MAX_TOUCHED as u64;
    let add = |i| Op::AddPhoto { photo: Box::new(Photo::new(PhotoId(i), Source::Demo { scene: 1 }, "a.jpg", "JPEG", 6, 4, "2026-01-01T00:00:00")) };
    c.apply(Op::Batch { ops: (1..=count).map(add).collect() }).unwrap();
    let before = c.revision;
    c.apply(Op::SetRating { id: PhotoId(1), rating: 3 }).unwrap();
    let pair = |i| Op::AddStack { stack: Stack { id: StackId(i), photos: vec![PhotoId(2 * i - 1), PhotoId(2 * i)], collapsed: false } };
    c.apply(Op::Batch { ops: (1..=count / 2).map(pair).collect() }).unwrap();
    assert_eq!(c.touched_since(before), None, "not every photo stacked is remembered");
    assert_eq!(c.photos_changed_since(before, Aspects::RATING), Some(vec![PhotoId(1)]));
    assert_eq!(c.photo_aspects_since(before), Some(Aspects::RATING.with(Aspects::STACK)));
}

/// Dragging one photo of an album somewhere else names that photo alone, however far it went.
#[test]
fn a_photo_dragged_in_an_album_is_the_only_one_touched() {
    let mut c = library();
    let album = AlbumId(1);
    c.apply(Op::SetAlbumPhotos { id: album, photos: ids(0b11111) }).unwrap();
    for (order, moved) in [([2, 3, 4, 1, 5], 1), ([5, 2, 3, 4, 1], 5), ([5, 2, 4, 3, 1], 3)] {
        let before = c.revision;
        c.apply(Op::SetAlbumPhotoOrder { id: album, order: order.map(PhotoId).to_vec() }).unwrap();
        let touched = c.touched_since(before).unwrap();
        assert!(touched.contains(&PhotoId(moved)) && touched.len() <= 2, "{order:?}: {touched:?}");
    }
}

/// Group changes, even broad changes to matching, are not photo changes. A
/// consumer that retries a failed decoder still needs every own-photo touch,
/// including touches with no tally aspect, and an honest unknown fallback.
#[test]
fn photo_touches_are_independent_of_group_changes_and_tally_aspects() {
    let mut c = library();
    let before = c.revision;
    c.apply(Op::SetAlbumPhotos { id: AlbumId(1), photos: vec![PhotoId(1)] }).unwrap();
    assert!(c.touched_since(before).unwrap().contains(&PhotoId(1)));
    assert_eq!(c.photos_touched_since(before), Some(vec![]));
    c.apply(Op::SetLabelName { label: ColorLabel::Blue, name: Some("Sky".into()) }).unwrap();
    assert_eq!(c.touched_since(before), None);
    assert_eq!(c.photos_touched_since(before), Some(vec![]));
    c.apply(Op::SetRating { id: PhotoId(2), rating: 3 }).unwrap();
    c.apply(Op::SetLensChecked { id: PhotoId(1), checked: "probe".into() }).unwrap();
    c.apply(Op::SetRating { id: PhotoId(2), rating: 4 }).unwrap();
    assert_eq!(c.photos_touched_since(before), Some(vec![PhotoId(1), PhotoId(2)]));
    c.revision += 1;
    assert_eq!(c.photos_touched_since(before), None);
}
