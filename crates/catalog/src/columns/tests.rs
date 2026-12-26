//! The columns say what the photos say. What a query was before them, every photo asked by [`Filter::matches_in`] and the
//! ones that match put in order by [`Sort::order`], is kept here to compare with, over libraries, filters, rules and
//! edits made at random from values that are hard on a shortcut: times that are none, names that differ in case or in
//! zeros, paths written in odd ways, text in other scripts, a NUL, files beside each other that are a pair, or nearly.

use lightcraft_meta::{Rect, Region, RegionKind};
use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;
use crate::rules::set_now;
use crate::{Album, AlbumId, Analysis, Filter, GroupBy, Match, Meta, Op, RatingOp, Rule, RuleSet, Sort, SortKey, Stack, mix64};

/// Picks at random, the same way for the same seed.
pub(crate) struct Dice(pub(crate) u64);

impl Dice {
    pub(crate) fn roll(&mut self, n: usize) -> usize {
        self.0 = mix64(self.0);
        (self.0 % n as u64) as usize
    }

    fn of<T: Clone>(&mut self, from: &[T]) -> T {
        from[self.roll(from.len())].clone()
    }

    pub(crate) fn one_in(&mut self, n: usize) -> bool {
        self.roll(n) == 0
    }

    pub(crate) fn text(&mut self, from: &[&str]) -> String {
        self.of(from).to_string()
    }

    fn maybe(&mut self, from: &[&str]) -> Option<String> {
        (!self.one_in(6)).then(|| self.text(from))
    }
}

const NAMES: &[&str] = &[
    "IMG_2.JPG",
    "img_10.jpg",
    "IMG_0002.jpg",
    "IMG_02.JPG",
    "img_2.jpg",
    "IMG_1-HDR.dng",
    "a-Pano-2.dng",
    "x-HDR-Pano.DNG",
    "20260801_123456_0001.NEF",
    "20260801_123456_0002.NEF",
    "20260801_123456_002.NEF",
    "İstanbul 1.jpg",
    "straße.jpg",
    "STRASSE.jpg",
    "",
];
const ODD_NAMES: &[&str] = &["a\0b.jpg", "\0"];
const TIMES: &[&str] = &[
    "2016-05-01T10:00:00",
    "2016-05-01T10:00:00.5",
    "2016-05-01T10:00:00.25",
    "2016-05-01T10:00:00.250+02:00",
    "2016-05-01T10:00:00Z",
    "2016-05-01T10:00",
    "2016-05-01T10",
    "2016-05-01",
    "2016-05",
    "2016",
    "2016-05-02T00:00:00",
    "2016-04-30T23:59:59",
    "2015-12-31T23:59:59",
    "2016-05-19T10:00:00",
];
const ODD_TIMES: &[&str] = &[
    "",
    "0000",
    "0000-00-00T00:00:00",
    "2016-13-01",
    "2016-05-00",
    "2016-05-01 10:00:00",
    "2016-05-01T24:00:00",
    " 2016-05-01",
    "2016-5-1",
    "日本時間",
    "2016年",
];
const FOLDERS: &[&str] = &["/pics/2016/", "/pics/2016/may/", "/pics/", "/Pics/2016/", "/pics/2017/"];
const ODD_FOLDERS: &[&str] = &[
    "",
    "/",
    "/pics/./2016/",
    "/pics/2017/../2016/",
    "/pics//2016/",
    "C:\\pics\\",
    "c:/pics/",
    "c:/",
    "//srv/share/",
    "//srv/share/pics/",
    "//srv/",
    "\\\\?\\c:\\pics\\",
    "//?/UNC/srv/share/",
    "//?/",
    "///pics/",
    "/pics/.hidden/",
];
const CAMERAS: &[&str] = &["Canon EOS R5", "NIKON Z 8", "nikon z 8", "", "K-1 \u{212a}elvin"];
const LENSES: &[&str] = &["RF24-70mm F2.8 L", "50mm f/1.8", "", "ΣΊΣΥΦΟΣ 35mm"];
const KEYWORDS: &[&str] = &["travel|Rome", "travel", "Travel|rome", "cat", "Ōsaka", " ", "sea side"];
const WORDS_IN_TEXT: &[&str] = &["Trip to Ōsaka", "canon", "", "", "", "10:30 re:", "ΣΊΣΥΦΟΣ", "Rome"];
const PEOPLE: &[&str] = &["Ana Lima", "ana lima", "Zoë"];
const FORMATS: &[&str] = &["JPEG", "jpg", "DNG", "NEF"];

fn meta(d: &mut Dice) -> Meta {
    let face =
        |name: String| Region { rect: Rect { x0: 0.4, y0: 0.4, x1: 0.6, y1: 0.6 }, kind: RegionKind::Face, name: Some(name), description: None };
    let mut m = Meta {
        title: d.text(WORDS_IN_TEXT),
        caption: d.text(WORDS_IN_TEXT),
        camera: d.text(CAMERAS),
        lens: d.text(LENSES),
        location: d.text(WORDS_IN_TEXT),
        film_stock: d.text(&["", "", "Portra 400"]),
        film_camera: d.text(&["", "", "Leica M6"]),
        film_lens: d.text(&["", "", "Summicron"]),
        iso: d.of(&[None, Some(100), Some(3200)]),
        aperture: d.of(&[None, Some(2.8), Some(8.0)]),
        focal_mm: d.of(&[None, Some(50.0), Some(85.5)]),
        shutter: d.text(&["", "1/250", "2"]),
        exposure_bias: d.of(&[None, Some(0.0), Some(0.7), Some(-1.0)]),
        serial_number: d.text(&["", "", "1234", "5678", "000"]),
        make: d.text(&["", "NIKON"]),
        city: d.text(&["", "", "Rome", "Ōsaka"]),
        country: d.text(&["", "", "Italy"]),
        gps: d.of(&[None, Some((35.0, 135.0))]),
        ..Default::default()
    };
    for _ in 0..d.roll(3) {
        m.keywords.push(d.text(KEYWORDS));
    }
    for _ in 0..d.roll(6).saturating_sub(3) {
        m.regions.push(face(d.text(PEOPLE)));
    }
    if d.one_in(20) {
        m.lens = "a\0b".into();
    }
    if d.one_in(20) {
        m.keywords.push("c\0d".into());
    }
    if d.one_in(20) {
        m.title = "e\0f".into();
    }
    m
}

fn source(d: &mut Dice, name: &str) -> Source {
    if d.one_in(8) {
        return Source::Demo { scene: 1 };
    }
    let folder = if d.one_in(3) { d.text(ODD_FOLDERS) } else { d.text(FOLDERS) };
    let name = if d.one_in(12) { d.text(&["", ".", "..", ".hidden.jpg"]) } else { name.to_string() };
    Source::File { path: format!("{folder}{name}") }
}

fn name(d: &mut Dice) -> String {
    match d.roll(40) {
        0 => d.text(ODD_NAMES),
        1 => "9".repeat(300) + ".jpg",
        2 => "0".repeat(300) + "1.jpg",
        _ => d.text(NAMES),
    }
}

fn time(d: &mut Dice) -> String {
    if d.one_in(5) { d.text(ODD_TIMES) } else { d.text(TIMES) }
}

/// A photo that can be the raw or the JPEG of `other`: beside it, under its name, of the same press or nearly.
fn beside(d: &mut Dice, other: &Photo, id: u64) -> Photo {
    let mut p = Photo { id: PhotoId(id), ..other.clone() };
    let raw = d.one_in(2);
    let extension = if raw { d.text(&["NEF", "dng"]) } else { d.text(&["JPG", "jpg", "jpeg", "HEIC", "tif"]) };
    let stem = other.file_name.rsplit_once('.').map_or(&*other.file_name, |(stem, _)| stem);
    p.file_name = format!("{}.{extension}", if d.one_in(3) { stem.to_uppercase() } else { stem.to_string() });
    p.format = if raw { "NEF".into() } else { extension.to_uppercase() };
    p.kind = if raw { MediaKind::Raw } else { MediaKind::Image };
    if let Source::File { path } = &mut p.source {
        let dir = path.rfind(['/', '\\']).map_or("", |at| &path[..=at]);
        *path = format!("{dir}{}", p.file_name);
    }
    match d.roll(12) {
        0 => p.captured = d.maybe(TIMES),
        1 => p.meta.camera = d.text(CAMERAS),
        2 => (p.width, p.height) = d.of(&[(40, 60), (6000, 4000), (40, 40), (0, 0)]),
        3 => p.meta.serial_number = d.text(&["", "0000", "1234", " 1234 "]),
        4 => p.deleted = !p.deleted,
        5 => p.local = !p.local,
        6 => p.copy_of = d.of(&[None, Some(PhotoId(1))]),
        7 => p.meta = meta(d),
        8 => p.flag = d.of(&[Flag::None, Flag::Pick, Flag::Reject]),
        _ => {}
    }
    p
}

/// A photo to put into `c`, one time in three beside one that is there.
fn another(d: &mut Dice, c: &Catalog, id: u64) -> Photo {
    let near = PhotoId(d.roll(c.next_photo as usize) as u64);
    match c.photo(near).filter(|_| d.one_in(3)) {
        Some(other) => beside(d, &other.clone(), id),
        None => photo(d, id),
    }
}

fn photo(d: &mut Dice, id: u64) -> Photo {
    let name = name(d);
    let format = d.text(FORMATS);
    let imported = if d.one_in(15) { time(d) } else { d.text(&["2016-05-03T08:00:00", "2016-05-03T09:00:00", "2016-05-18T08:00:00"]) };
    let mut p = Photo::new(PhotoId(id), source(d, &name), &name, &format, 60, 40, &imported);
    p.captured = (!d.one_in(8)).then(|| time(d));
    p.rating = d.roll(6) as u8;
    p.flag = d.of(&[Flag::None, Flag::Pick, Flag::Reject]);
    p.label = d.of(&[None, Some(ColorLabel::Red), Some(ColorLabel::Blue)]);
    p.kind = d.of(&[MediaKind::Image, MediaKind::Image, MediaKind::Raw, MediaKind::Video]);
    p.deleted = d.one_in(8);
    p.local = d.one_in(8);
    p.copy_of = d.one_in(8).then_some(PhotoId(1));
    p.file_size = d.roll(3) as u64;
    p.ingest = d.of(&[None, Some(1), Some(2)]);
    p.stop_hint = d.of(&[crate::StopHint::None, crate::StopHint::None, crate::StopHint::Break, crate::StopHint::Join]);
    p.edited = d.of(&[None, None, Some("2016-05-10T10:00:00".to_string()), Some("2016-05-11T10:00:00".to_string())]);
    p.content_hash = d.of(&[None, Some("a".to_string()), Some("b".to_string()), Some("a:dup2".to_string())]);
    p.analysis = d.of(&[None, Some(Analysis { sharpness: 0.5, ..Default::default() })]);
    p.meta = meta(d);
    p
}

/// An op that changes something a column, or an order, is made of. Some can't be applied, and then change nothing.
pub(crate) fn op(d: &mut Dice, c: &Catalog) -> Op {
    let count = c.photos.len() as u64 + 3;
    let id = PhotoId(d.roll(count as usize) as u64 + 1);
    let some = |d: &mut Dice| -> Vec<PhotoId> {
        let mut ids: Vec<PhotoId> = (0..d.roll(6)).map(|_| PhotoId(d.roll(count as usize) as u64 + 1)).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    };
    match d.roll(28) {
        0 | 23 => {
            let id = c.next_photo + d.of(&[0, 0, 0, 3]);
            Op::AddPhoto { photo: Box::new(another(d, c, id)) }
        }
        24 => match c.photo(id) {
            // (a file is renamed or moved to where another is, or its settings are read again)
            Some(p) => {
                let other = another(d, c, 0);
                Op::Relink { id, source: other.source, file_name: other.file_name, format: Some(p.format.clone()), kind: Some(p.kind) }
            }
            None => Op::SetStopHint { id, hint: crate::StopHint::Join },
        },
        25 => Op::SetStopHint { id, hint: d.of(&[crate::StopHint::None, crate::StopHint::Break, crate::StopHint::Join]) },
        26 => Op::SetLibrarySettings { settings: crate::LibrarySettings { pairs: d.one_in(2), stack_gap_ms: d.of(&[2000, 2000, 500, 30_000]) } },
        27 => Op::RenameAlbum { id: AlbumId(d.roll(6) as u64 + 1), name: d.text(&["Best of", "Rest", "best"]) },
        1 => c.delete_permanently_ops(id),
        2 => Op::SetRating { id, rating: d.roll(6) as u8 },
        3 => Op::SetFlag { id, flag: d.of(&[Flag::None, Flag::Pick, Flag::Reject]) },
        4 => Op::SetLabel { id, label: d.of(&[None, Some(ColorLabel::Red), Some(ColorLabel::Green)]) },
        5 | 6 => Op::SetMeta { id, meta: Box::new(meta(d)) },
        7 => Op::SetCaptured { id, captured: d.maybe(TIMES) },
        8 => {
            let file_name = name(d);
            Op::SetFile { id, source: source(d, &file_name), file_name }
        }
        9 => {
            let file_name = name(d);
            Op::Relink { id, source: source(d, &file_name), file_name, format: d.maybe(FORMATS), kind: d.of(&[None, Some(MediaKind::Raw)]) }
        }
        10 => Op::SetDeleted { id, deleted: d.one_in(2) },
        11 => Op::SetLocal { id, local: d.one_in(2) },
        12 => Op::AddStack { stack: Stack { id: StackId(c.next_stack), photos: some(d), collapsed: d.one_in(2) } },
        13 => Op::SetStack { id: StackId(d.roll(4) as u64 + 1), photos: some(d), collapsed: d.one_in(2) },
        14 => Op::RemoveStack { id: StackId(d.roll(4) as u64 + 1) },
        15 => Op::SetAlbumPhotos { id: AlbumId(1), photos: some(d) },
        16 => Op::SetKeyword {
            path: "travel".into(),
            info: Some(crate::keywords::KeywordInfo { synonyms: d.of(&[vec![], vec!["Journey".into(), "far away".into()]]), ..Default::default() }),
        },
        17 => Op::SetAnalysis { id, analysis: d.of(&[None, Some(Analysis { sharpness: 0.9, best: true, group: Some(1), ..Default::default() })]) },
        18 => {
            let mut settings = c.photo(id).map(|p| (*p.develop).clone()).unwrap_or_default();
            settings.light.exposure = d.of(&[0.0, 1.0]);
            let edited = d.maybe(&["2016-05-10T10:00:00", "2016-05-19T10:00:00"]);
            Op::SetDevelop { id, settings: Arc::new(settings), label: "Exposure".into(), edited }
        }
        19 => Op::SetAlbumPhotoOrder { id: AlbumId(1), order: some(d).into_iter().rev().collect() },
        20 => Op::SetAlbumRules { id: AlbumId(3), rules: Box::new(Filter { rating: d.roll(6) as u8, ..Default::default() }) },
        21 => Op::SetLabelName { label: ColorLabel::Red, name: d.maybe(&["Rot", "Sky"]) },
        22 => Op::RemoveAlbum { id: AlbumId(d.of(&[2, 6])) },
        // several, the last of which fails half the time: then all of it is taken back
        _ => Op::Batch {
            ops: vec![
                op(d, c),
                Op::SetFlag { id, flag: Flag::Pick },
                Op::SetFile { id: PhotoId(d.of(&[1, 999])), file_name: "b.jpg".into(), source: Source::Demo { scene: 1 } },
            ],
        },
    }
}

fn field(d: &mut Dice) -> Rule {
    let yes = |d: &mut Dice| json!(d.one_in(2));
    let date = |d: &mut Dice| -> (&'static str, Value) {
        let at = |d: &mut Dice| json!(if d.one_in(8) { d.text(ODD_TIMES) } else { d.text(TIMES) });
        match d.roll(8) {
            0 => ("isEmpty", Value::Null),
            1 => ("between", json!([at(d), at(d)])),
            2 => ("inLast", json!({"n": d.of(&[1, 17, 18, 0, 999_999]), "unit": d.of(&["days", "years"])})),
            3 => ("notInLast", json!({"n": d.of(&[1, 17, 18, 0, 999_999]), "unit": "days"})),
            4 | 5 => ("is", at(d)),
            6 => ("after", at(d)),
            _ => ("before", at(d)),
        }
    };
    let text = |d: &mut Dice, from: &[&str]| {
        let op = d.of(&["contains", "notContains", "is", "isNot", "startsWith", "isEmpty", "isNotEmpty"]);
        (op, json!(d.text(from).split_whitespace().next().unwrap_or("")))
    };
    let either = |d: &mut Dice| d.of(&["is", "isNot"]);
    let name = d.of(&[
        "rating",
        "flag",
        "label",
        "kind",
        "virtualCopy",
        "stacked",
        "camera",
        "lens",
        "format",
        "keywords",
        "keywordCount",
        "missing",
        "captureDate",
        "captureDate",
        "importDate",
        "editDate",
        "album",
        "album",
        "text",
        "fileName",
        "filePath",
        "edited",
        "person",
        "sameContent",
        "iso",
        "nonsense",
    ]);
    let (op, value) = match name {
        "rating" | "keywordCount" => (d.of(&["is", "gte", "lte", "isNot"]), json!(d.roll(6))),
        "flag" => (either(d), json!(d.text(&["pick", "rejected", "none"]))),
        "label" => (either(d), json!(d.text(&["red", "none", "Rot", "Sky"]))),
        "kind" => (either(d), json!(d.text(&["raw", "image"]))),
        "virtualCopy" | "stacked" | "edited" | "sameContent" => ("is", yes(d)),
        "camera" => text(d, CAMERAS),
        "lens" => text(d, LENSES),
        "format" => text(d, FORMATS),
        "keywords" => text(d, KEYWORDS),
        "person" => text(d, PEOPLE),
        "missing" => (either(d), json!(d.text(&["keywords", " Camera ", "rating", "flag", "label", "title", "gps", "nonsense"]))),
        "captureDate" | "importDate" | "editDate" => date(d),
        "album" => (either(d), json!(d.roll(6) + 1)),
        "iso" => ("gte", json!(200)),
        _ => text(d, &["img", "ōsaka", "canon", "pics", "10"]),
    };
    Rule::Field { field: name.into(), op: op.into(), value }
}

fn rules(d: &mut Dice, depth: usize) -> RuleSet {
    let rules = (0..d.roll(4)).map(|_| if depth > 0 && d.one_in(5) { Rule::Group { group: rules(d, depth - 1) } } else { field(d) }).collect();
    RuleSet { mode: d.of(&[Match::All, Match::Any, Match::None]), rules }
}

pub(crate) const TOKENS: &[&str] = &[
    "img",
    "2",
    "ōsaka",
    "STRASSE",
    "straße",
    "istanbul",
    "i̇stanbul",
    "canon",
    "ς",
    "σ",
    "rome",
    "journey",
    "far",
    "\"far away\"",
    "\"trip to\"",
    "10:30",
    "re:",
    "jpeg",
    "ana",
    "\"ana lima\"",
    "rating:3",
    "rating:>=2",
    "stars:<x",
    "flag:pick",
    "label:red",
    "color:none",
    "iso:>200",
    "f:2.8",
    "camera:nikon",
    "camera:",
    "lens:50",
    "film:portra",
    "filmcamera:leica",
    "keyword:travel",
    "kw:rome",
    "-kw:travel",
    "-keyword:",
    "kw:\"far away\"",
    "kw:journey",
    "person:ana",
    "person:\"ana lima\"",
    "type:raw",
    "kind:video",
    "edited:no",
    "date:2016-05",
    "date:201",
    "date:2016-05-0",
    "date:2016-05-01t1",
    "file:nef",
    "who:\"ana lima\"",
    "virtual:true",
    "copy:yes",
    "name:img",
    "file:",
    "name:\"img_2\"",
    "zzz",
    "\"\"",
    "a\0b",
    "\0",
    "\"c\0d\"",
    "elvin",
    "k-1",
    "nef dng",
];

/// What a search can say since it can be more than words, and what it only looks like.
const MORE_TOKENS: &[&str] = &[
    "picks",
    "rejects",
    "undecided",
    "edited",
    "unedited",
    "unrated",
    "-img",
    "-\"trip to\"",
    "-picks",
    "rating:3+",
    "rating:1,5",
    "rating:4..2",
    "flag:undecided,pick",
    "label:none,red",
    "label:rot",
    "kind:jpeg",
    "kind:image,raw",
    "ext:jpg,nef",
    "-ext:.heic",
    "date:2016-05-01..2016-05-02",
    "date:2016-05-02..",
    "date:2015,2016-05-02",
    "date:last-18d",
    "last:19d",
    "from:2016-05",
    "to:2016-05-01",
    "import:2016-05-03",
    "import:#1",
    "import:last",
    "import:last-3d",
    "camera:nikon,canon",
    "iso:100..400",
    "iso:<200",
    "f:<=2.8",
    "f:f/8",
    "focal:50..85.5",
    "focal:85.5mm",
    "shutter:1/250",
    "shutter:1/500..1/60",
    "shutter:>1",
    "keyword:travel,cat",
    "person:zoë,\"ana lima\"",
    "name:img,nef",
    "title:trip",
    "caption:osaka,ōsaka",
    "place:rome",
    "city:ōsaka",
    "country:ita",
    "folder:2016",
    "folder:pics/2016",
    "album:best",
    "album:rest,a",
    "burst:2+",
    "burst:1",
    "has:gps",
    "has:faces",
    "has:people",
    "has:jpeg",
    "has:raw,heif",
    "has:title,place",
    "has:caption",
    "has:keywords",
    "camra:x",
    "rating:",
    "flag:maybe",
    ".jpg",
    "2.nef",
    "heic",
];

fn search_text(d: &mut Dice) -> String {
    let mut text = Vec::new();
    for _ in 0..d.roll(5) {
        text.push(match d.roll(10) {
            0 => d.text(&["OR", "|", "AND", "NOT", "or"]),
            1 => d.text(&["(", ")", "-(", "(2)"]),
            2 => format!("({}", d.text(MORE_TOKENS)),
            3 => format!("{})", d.text(TOKENS)),
            4..7 => d.text(MORE_TOKENS),
            _ => d.text(TOKENS),
        });
    }
    text.join(" ")
}

/// A filter that asks for `n` things.
pub(crate) fn filter(d: &mut Dice, n: usize) -> Filter {
    let mut f = Filter::default();
    let date = |d: &mut Dice| Some(if d.one_in(6) { d.text(ODD_TIMES) } else { d.text(TIMES) });
    for _ in 0..n {
        match d.roll(31) {
            0 => (f.rating, f.rating_op) = (d.roll(6) as u8, d.of(&[RatingOp::AtLeast, RatingOp::AtMost, RatingOp::Exactly])),
            1 => f.flag = Some(d.of(&[Flag::None, Flag::Pick, Flag::Reject])),
            2 => f.label = Some(d.of(&[ColorLabel::Red, ColorLabel::Blue])),
            3 => f.labels = vec![ColorLabel::Red, ColorLabel::Green],
            4 => f.unlabeled = true,
            5 => f.flags = vec![Flag::Pick, Flag::None],
            6 => f.kind = Some(d.of(&[MediaKind::Image, MediaKind::Raw])),
            7 => f.jpeg_only = true,
            8 => f.edited = Some(d.one_in(2)),
            9 => f.virtual_copy = Some(d.one_in(2)),
            10 | 11 => f.album = Some(AlbumId(d.roll(6) as u64 + 1)),
            12 => f.deleted = true,
            13 => f.date = date(d),
            14 => f.date_from = date(d),
            15 => f.date_to = date(d),
            16 => f.imported = date(d).filter(|_| d.one_in(2)).or(Some("2016-05-03".into())),
            17 => f.imported_from = date(d).filter(|_| d.one_in(2)).or(Some("2016-05-03T09".into())),
            18 => f.library_folder = Some(if d.one_in(3) { d.text(ODD_FOLDERS) } else { d.text(FOLDERS) }),
            19 => (f.folder, f.subfolders) = (Some(if d.one_in(3) { d.text(ODD_FOLDERS) } else { d.text(FOLDERS) }), d.one_in(2)),
            20 => f.keyword = Some(d.text(KEYWORDS)),
            21 => f.missing = Some(d.text(&["keywords", "camera", "rating", "title", "gps", "nonsense"])),
            22 => f.person = Some(d.text(PEOPLE)),
            23 => f.camera = Some(d.text(CAMERAS)),
            24 => f.lens = Some(d.text(&["50", "RF", "σίσυφος", ""])),
            25 => f.film_stock = Some(d.text(&["portra", ""])),
            26 => f.merged = Some(d.text(&["any", "hdr", "panorama", "hdrPanorama", "nonsense"])),
            27 => f.only = (0..d.roll(9)).map(|_| PhotoId(d.roll(40) as u64 + 1)).collect(),
            28 => f.only_none = d.one_in(3),
            29 => f.rule_set = Some(rules(d, 2)),
            _ => f.text = search_text(d),
        }
    }
    f
}

pub(crate) fn sort(d: &mut Dice) -> Sort {
    const KEYS: [SortKey; 9] = [
        SortKey::CaptureDate,
        SortKey::ImportDate,
        SortKey::EditDate,
        SortKey::FileName,
        SortKey::Rating,
        SortKey::Flag,
        SortKey::FileSize,
        SortKey::Random,
        SortKey::Custom,
    ];
    Sort { key: d.of(&KEYS), ascending: d.one_in(2), seed: d.roll(3) as u64, ..Default::default() }
}

/// A query as it was before the columns: every photo asked, and those that match sorted photo by photo.
fn asked(c: &Catalog, f: &Filter, sort: &Sort) -> Vec<PhotoId> {
    let prepared = f.prepare(c);
    let mut found: Vec<&Photo> = c.photos().map(|p| &**p).filter(|p| f.matches_in(p, c, &prepared)).collect();
    let album = f.album.filter(|a| sort.key == SortKey::Custom && c.has_custom_order(*a));
    let order = album.map(|a| c.all_shown_for(c.album_photo_order(a)));
    found.sort_by(|a, b| match &order {
        Some(order) => {
            let at = |p: &Photo| order.iter().position(|id| *id == p.id);
            if sort.ascending { at(a).cmp(&at(b)) } else { at(b).cmp(&at(a)) }
        }
        None => sort.order_in(a, b, c),
    });
    found.into_iter().map(|p| p.id).collect()
}

/// Photos of every kind, with the ids of some that went missing between them, two albums and four smart ones, of which the later ones
/// can ask about the earlier.
pub(crate) fn library(d: &mut Dice) -> Catalog {
    let mut c = Catalog::new();
    for id in 1..=20 {
        if !d.one_in(6) {
            let photo = another(d, &c, id);
            c.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        }
    }
    let ids = |d: &mut Dice| (1..=20).map(PhotoId).filter(|id| c.photo(*id).is_some() && d.one_in(2)).collect::<Vec<_>>();
    let (a, b) = (ids(d), ids(d));
    c.apply(Op::AddAlbum { album: Album { photos: a, ..Album::new(AlbumId(1), "A") } }).unwrap();
    c.apply(Op::AddAlbum { album: Album { photos: b, ..Album::new(AlbumId(2), "B") } }).unwrap();
    for id in 3..=6 {
        let n = d.roll(3);
        let f = Filter { rule_set: Some(rules(d, 1)), album: None, deleted: false, ..filter(d, n) };
        // (an album that would include itself is refused, in one library of a few it is let through)
        let add = Op::AddAlbum { album: Album { smart: Some(Box::new(f)), ..Album::new(AlbumId(id), "S") } };
        let _ = if d.one_in(12) { c.apply(add) } else { c.apply_new(add) };
    }
    c
}

/// Every row says of its photo what the photo says now, as columns made now do.
pub(crate) fn assert_current(c: &Catalog) {
    let (kept, now) = (c.columns(), Columns::of(c));
    let row = |of: &Columns, id: PhotoId| {
        let row = of.row_of(id)?;
        let chunk = &of.chunks[row / ROWS];
        let r = chunk.row(row % ROWS)?;
        let pools = &of.pools;
        let texts =
            [pools.gear.get(r.gear), pools.folder.get(r.folder), pools.keywords.get(r.keywords), pools.body.get(r.body), pools.place.get(r.place)];
        let own = (texts.map(str::to_string), chunk.text_of(row % ROWS).to_string());
        let pair = (of.id_at(of.lead_of(row)), of.companions_at(row).to_vec());
        Some((r.tags, r.captured, r.imported, r.name, r.facts, own, of.stack_at(row), pair))
    };
    for p in c.photos() {
        assert_eq!(row(kept, p.id), row(&now, p.id), "photo {}", p.id.0);
    }
    assert_eq!(kept.live().count(), c.photos().count(), "no row is left with a photo that is gone");
    assert_eq!(kept.odd_stacks, now.odd_stacks);
}

/// What is counted and arranged from the columns is what every photo gives, as it was counted before them.
fn counts_agree(c: &Catalog) -> std::result::Result<(), TestCaseError> {
    let library: Vec<&Photo> = c.photos().map(|p| &**p).filter(|p| p.in_library() && c.companion_of(p.id).is_none()).collect();
    let counted = c.library_counts();
    let flagged = |flag| library.iter().filter(|p| c.exposure_flag(p.id) == flag).count();
    prop_assert_eq!((counted.total, counted.picks, counted.rejects), (library.len(), flagged(Flag::Pick), flagged(Flag::Reject)));
    prop_assert_eq!(counted.deleted, c.photos().filter(|p| p.deleted && c.companion_of(p.id).is_none()).count());

    let values = |of: fn(&Meta) -> &String| {
        let mut n: std::collections::BTreeMap<String, usize> = Default::default();
        library.iter().for_each(|p| *n.entry(of(&p.meta).clone()).or_default() += 1);
        n.into_iter().collect::<Vec<_>>()
    };
    let gear = c.gear_counts();
    prop_assert_eq!(gear.cameras, values(|m| &m.camera));
    prop_assert_eq!(gear.lenses, values(|m| &m.lens));
    prop_assert_eq!(gear.film_stocks, values(|m| &m.film_stock));
    prop_assert_eq!(gear.film_cameras, values(|m| &m.film_camera));
    prop_assert_eq!(gear.film_lenses, values(|m| &m.film_lens));

    let mut keywords: std::collections::BTreeMap<String, usize> = Default::default();
    library.iter().flat_map(|p| &p.meta.keywords).for_each(|k| *keywords.entry(k.clone()).or_default() += 1);
    for k in keywords.keys() {
        let with = |p: &&&Photo| p.meta.keywords.iter().any(|x| x.to_lowercase() == k.to_lowercase());
        prop_assert_eq!(c.keyword_index().photos_of(k).to_vec(), library.iter().filter(with).map(|p| p.id).collect::<Vec<_>>(), "{}", k);
    }
    prop_assert_eq!(c.keywords(), keywords.into_iter().collect::<Vec<_>>());

    let mut days: std::collections::BTreeMap<String, usize> = Default::default();
    for d in library.iter().filter_map(|p| p.captured.as_deref()) {
        if let (Some(_), Some(_), Some(day)) = (d.get(..4), d.get(..7), d.get(..10)) {
            *days.entry(day.to_string()).or_default() += 1;
        }
    }
    let groups = c.date_groups();
    let mut shown: Vec<(String, usize)> = groups.iter().flat_map(|y| y.days.clone()).collect();
    shown.sort();
    prop_assert_eq!(shown, days.into_iter().collect::<Vec<_>>());
    prop_assert!(
        groups.iter().all(|y| y.count == y.days.iter().map(|d| d.1).sum::<usize>() && y.count == y.months.iter().map(|m| m.1).sum::<usize>())
    );

    let folders: usize = library.iter().filter(|p| matches!(&p.source, Source::File { path } if path.contains(['/', '\\']))).count();
    fn own(nodes: &[crate::FolderNode]) -> usize {
        nodes.iter().map(|n| n.own + own(&n.children)).sum()
    }
    prop_assert!(own(&c.folder_tree()) <= folders);

    for key in [SortKey::CaptureDate, SortKey::ImportDate, SortKey::EditDate] {
        let list = c.arrange_stacks(&c.query(&Filter::default(), &Sort { key, ..Default::default() }));
        for by in [GroupBy::Day, GroupBy::Month, GroupBy::Year, GroupBy::Auto] {
            let asked = crate::dates::date_runs_of(&list, &c.stack_index(), by, |_, id| c.date_group(id, key, by));
            prop_assert_eq!(c.date_runs(&list, key, by), asked, "{:?} {:?}", key, by);
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Any filter in any order, in any library, before and after any ops, their undo and in a copy.
    #[test]
    fn a_query_is_what_every_photo_asked_gives(seed in any::<u64>()) {
        set_now(Some("2016-05-20T10:00:00".into()));
        let d = &mut Dice(seed);
        let mut c = library(d);
        let views: Vec<(Filter, Sort)> = (0..12).map(|i| (filter(d, i % 4), sort(d))).collect();
        let mut undo = Vec::new();
        for step in 0..12 {
            for (f, sort) in &views {
                let want = asked(&c, f, sort);
                prop_assert_eq!(c.count(f), want.len(), "step {}: {:?}", step, f);
                prop_assert_eq!(c.query(f, sort), want, "step {}: {:?} {:?}", step, f, sort);
            }
            let smart: Vec<AlbumId> = c.albums().filter(|a| a.is_smart()).map(|a| a.id).collect();
            for (album, count) in crate::tally::AlbumTally::of(&c).counts() {
                let shown = |p: &&Arc<Photo>| c.album_contains(*album, p) && !p.deleted && c.companion_of(p.id).is_none();
                let asked: Vec<PhotoId> = c.photos().filter(shown).map(|p| p.id).collect();
                prop_assert_eq!(*count, asked.len(), "step {}: {:?}", step, c.album(*album));
                if smart.contains(album) {
                    prop_assert_eq!(c.album_photos(*album), asked, "step {}: {:?}", step, c.album(*album));
                }
            }
            assert_current(&c);
            counts_agree(&c)?;
            crate::tests_pairs::pairs_agree(&c)?;
            crate::tests_stops::stops_agree(&c)?;
            crate::tests_stops::tallies_agree(&c, &views)?;
            let next = if d.one_in(4) { undo.pop() } else { None }.unwrap_or_else(|| op(d, &c));
            if d.one_in(6) {
                let copy = c.clone();
                undo.extend(c.apply(next));
                assert_current(&copy);
            } else {
                undo.extend(c.apply(next));
            }
        }
    }

    /// The key of a name sorts as the names do, as far as it goes.
    #[test]
    fn a_name_key_sorts_as_the_names_do(a in "[aBİß0-9_. ]{0,12}|[a0-1]{0,20}|\\PC{0,6}", b in "[aBİß0-9_. ]{0,12}|[a0-1]{0,20}|\\PC{0,6}") {
        let (ka, kb) = (NameKey::of(&a), NameKey::of(&b));
        prop_assume!(!ka.odd && !kb.odd);
        let names = crate::query::cmp_name(&a, &b);
        if ka.key != kb.key {
            prop_assert_eq!(ka.key.cmp(&kb.key), names, "{} {}", a, b);
        } else if !ka.long && !kb.long {
            prop_assert_eq!(names, std::cmp::Ordering::Equal, "{} {}", a, b);
        }
    }
}

/// A time sorts by what it says, a part that is missing before every value the part can have, and what is no time after no
/// time at all.
#[test]
fn time_keys_sort_as_times_do() {
    let in_order = [
        None,
        Some("no time"),
        Some("2015-12-31T23:59:59.9"),
        Some("2016"),
        Some("2016-05"),
        Some("2016-05-01"),
        Some("2016-05-01T00"),
        Some("2016-05-01T00:00"),
        Some("2016-05-01T00:00:00"),
        Some("2016-05-01T10:00:00"),
        Some("2016-05-01T10:00:00.05"),
        Some("2016-05-01T10:00:00.25-08:00"),
        Some("2016-05-01T10:00:00.5+02:00"),
        Some("2016-05-01T10:00:01"),
    ];
    let keys: Vec<TimeKey> = in_order.iter().map(|t| time_key(*t)).collect();
    assert!(keys.is_sorted_by(|a, b| a < b), "{keys:?}");
}

/// A library too big for one chunk: photos in the second and at the edges are found, sorted, edited and added like those in
/// the first, and a copy made before keeps what it had.
#[test]
fn rows_go_on_past_a_chunk() {
    let d = &mut Dice(7);
    let mut c = Catalog::new();
    let count = ROWS as u64 * 2 + 5;
    let ops = (1..=count).map(|id| Op::AddPhoto { photo: Box::new(photo(d, id)) }).collect();
    c.apply(Op::Batch { ops }).unwrap();
    let views: Vec<(Filter, Sort)> = (0..30).map(|i| (filter(d, i % 4), sort(d))).collect();
    let check = |c: &Catalog| {
        for (f, sort) in &views {
            assert_eq!(c.query(f, sort), asked(c, f, sort), "{f:?} {sort:?}");
        }
        assert_current(c);
    };
    check(&c);
    let copy = c.clone();
    for id in [ROWS as u64, ROWS as u64 + 1, count, count + 1] {
        c.apply(Op::SetMeta { id: PhotoId(id), meta: Box::new(meta(d)) }).ok();
        c.apply(Op::AddPhoto { photo: Box::new(photo(d, id)) }).ok();
    }
    c.apply(Op::AddStack { stack: Stack { id: StackId(1), photos: vec![PhotoId(ROWS as u64), PhotoId(ROWS as u64 + 1)], collapsed: true } }).unwrap();
    check(&c);
    check(&copy);
}

/// Sorting in parts, side by side, gives what sorting at once does, equal ones in the order they came.
#[test]
fn a_long_sort_is_a_sort() {
    let mut parts: Vec<(u64, usize)> = (0..300_000).map(|i| (mix64(i as u64) % 1000, i)).collect();
    let mut whole = parts.clone();
    order::sort_by_key(&mut parts, |(key, _)| *key);
    whole.sort();
    assert!(parts == whole);
}

/// Ids far apart (another program's, or a library most of which went) get no rows for the ids between them; a photo whose
/// id is among them still finds its place.
#[test]
fn ids_far_apart_take_no_room() {
    let d = &mut Dice(3);
    let mut c = Catalog::new();
    for id in [5, 1 << 40, 1 << 60] {
        c.apply(Op::AddPhoto { photo: Box::new(photo(d, id)) }).unwrap();
    }
    assert_eq!(c.columns().len(), 3);
    c.apply(Op::AddPhoto { photo: Box::new(photo(d, 1 << 50)) }).unwrap();
    c.apply(Op::AddPhoto { photo: Box::new(photo(d, 1 << 61)) }).unwrap();
    assert_eq!(c.query(&Filter::default(), &Sort::default()), asked(&c, &Filter::default(), &Sort::default()));
    assert_current(&c);
}
