//! Import → Move: files (and their sidecars) end up at the destination, and a source is removed
//! only when its move fully succeeded. Temp dirs only.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::Session;
use crate::import_move::{Fault, inject};

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lc-move-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The clock these tests run on; an undated file is pinned to it too (see `write_png`).
const CLOCK: &str = "2026-01-14T05:58:48";

pub(super) fn write_png(path: &Path, seed: u8) {
    let (w, h) = (40usize, 24usize);
    let data: Vec<[u8; 4]> = (0..w * h).map(|i| [(i % w * 5) as u8, (i / w * 7) as u8, seed, 255]).collect();
    let img = lightcraft_raster::Rgba8 { width: w, height: h, data };
    let bytes = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    // Undated files take the file's date, read in the host's zone (issue #2284), so the file is
    // pinned to the instant this machine reads as the tests' clock time rather than to a fixed one.
    let secs = crate::import::local_instant(CLOCK).and_then(|s| u64::try_from(s).ok()).unwrap_or(0);
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
}

fn xmp(rating: u8) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="{rating}"/></rdf:RDF></x:xmpmeta>"#
    )
}

fn session() -> Session {
    let mut s = Session::new().with_fs();
    // undated files are filed by the import time
    s.clock = Box::new(|| "2026-01-14T05:58:48".to_string());
    s
}

fn import_move(s: &mut Session, paths: &[&Path], dest: &Path, extra: Value) -> Value {
    let mut p =
        json!({"paths": paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(), "mode": "move", "destination": dest.to_string_lossy()});
    if let (Some(o), Some(e)) = (p.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    s.execute("library.import", &p).unwrap()
}

fn len(v: &Value, key: &str) -> usize {
    v[key].as_array().map(Vec::len).unwrap_or(0)
}

fn photo_paths(s: &Session) -> Vec<String> {
    let mut v: Vec<String> = s
        .catalog
        .photos()
        .filter_map(|p| match &p.source {
            lightcraft_catalog::Source::File { path } => Some(path.clone()),
            _ => None,
        })
        .collect();
    v.sort();
    v
}

fn files_under(d: &Path) -> Vec<String> {
    fn walk(d: &Path, base: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                out.push(p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(d, d, &mut out);
    out.sort();
    out
}

/// Same volume: renamed into the folder template, sidecars (both namings) along, sources gone,
/// the catalog points at the new files; undo forgets the photos but leaves the files.
#[test]
fn move_into_a_folder_template_with_sidecars() {
    let base = temp_dir("same");
    let (card, dest) = (base.join("card"), base.join("Photos"));
    write_png(&card.join("a.png"), 1);
    std::fs::write(card.join("a.xmp"), xmp(3)).unwrap();
    write_png(&card.join("b.png"), 2);
    std::fs::write(card.join("b.png.xmp"), xmp(4)).unwrap();
    let a_bytes = std::fs::read(card.join("a.png")).unwrap();
    let mut s = session();
    let r = import_move(&mut s, &[&card], &dest, json!({"organize": "{date:%Y}/{date:%Y%m%d}", "rename": "{date:%Y%m%d}_{seq:3}"}));
    assert_eq!(len(&r, "imported"), 2, "{r}");
    assert_eq!(len(&r, "moved"), 2, "{r}");
    assert_eq!(len(&r, "kept"), 0, "{r}");
    assert_eq!(
        files_under(&dest),
        ["2026/20260114/20260114_001.png", "2026/20260114/20260114_001.xmp", "2026/20260114/20260114_002.png", "2026/20260114/20260114_002.png.xmp"]
    );
    assert_eq!(files_under(&card), Vec::<String>::new(), "the card is empty");
    assert_eq!(std::fs::read(dest.join("2026/20260114/20260114_001.png")).unwrap(), a_bytes);
    let day = dest.join("2026").join("20260114");
    assert_eq!(photo_paths(&s), [day.join("20260114_001.png").to_string_lossy(), day.join("20260114_002.png").to_string_lossy()]);
    let mut ratings: Vec<u8> = s.catalog.photos().map(|p| p.rating).collect();
    ratings.sort();
    assert_eq!(ratings, [3, 4], "the sidecars were read");
    assert_eq!(r["moved"][0]["sidecars"][0], day.join("20260114_001.xmp").to_string_lossy().as_ref());
    // undo: the photos leave the library, the moved files stay where they are now
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.catalog.len(), 0);
    assert_eq!(files_under(&dest).len(), 4);
    let _ = std::fs::remove_dir_all(&base);
}

/// Another volume (no hard links): copied, verified and only then the source removed.
#[test]
fn move_across_volumes_copies_then_removes() {
    let base = temp_dir("xvol");
    let (card, dest) = (base.join("card"), base.join("out"));
    write_png(&card.join("a.png"), 1);
    std::fs::write(card.join("a.xmp"), xmp(2)).unwrap();
    let bytes = std::fs::read(card.join("a.png")).unwrap();
    let mut s = session();
    inject(Fault::NoLink);
    let r = import_move(&mut s, &[&card], &dest, json!({"organize": "flat"}));
    inject(Fault::None);
    assert_eq!(len(&r, "moved"), 1, "{r}");
    assert_eq!(files_under(&dest), ["a.png", "a.xmp"]);
    assert_eq!(std::fs::read(dest.join("a.png")).unwrap(), bytes);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(std::fs::metadata(dest.join("a.png")).unwrap().nlink(), 1, "a real copy, not a link");
    }
    assert!(!card.join("a.png").exists() && !card.join("a.xmp").exists());
    let _ = std::fs::remove_dir_all(&base);
}

/// Hands out at most 8 KiB per read, as `io::copy` reads a file.
struct Trickle<'a>(&'a [u8]);

impl std::io::Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(8192).min(self.0.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

/// Keeps what is written and counts the writes.
#[derive(Default)]
struct CountedWrites {
    data: Vec<u8>,
    writes: usize,
}

impl std::io::Write for CountedWrites {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.writes += 1;
        self.data.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Copies to another volume reach it in 1 MiB writes, not one per 8 KiB read: on a network share
/// every write waits for the server (issue #3561).
#[test]
fn copies_are_written_in_large_chunks() {
    use crate::import_move::{COPY_CHUNK, copy_in_chunks};
    for len in [0, 1, COPY_CHUNK - 1, COPY_CHUNK, COPY_CHUNK + 1, 3 * COPY_CHUNK + 12_345] {
        let src: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
        let mut out = CountedWrites::default();
        let n = copy_in_chunks(&mut Trickle(&src), &mut out).unwrap();
        assert_eq!(n, len as u64);
        assert!(out.data == src, "{len} bytes: the copy differs");
        assert_eq!(out.writes, len.div_ceil(COPY_CHUNK), "{len} bytes");
    }
}

/// Both copies to another volume go through `copy_in_chunks`: moving a photo
/// (`RealFs::copy_no_replace`) and Import > Copy (`copy_verified`). A caller back on `io::copy`
/// would write 8 KiB at a time on Windows again (issue #3561).
#[test]
fn copies_to_another_volume_go_through_large_chunks() {
    use crate::import_move::{CHUNKED_COPIES, COPY_CHUNK, copy_verified};
    use crate::rename::{MoveFs, RealFs};
    let base = temp_dir("chunkedcopies");
    let src = base.join("src.bin");
    let bytes: Vec<u8> = (0..2 * COPY_CHUNK + 7).map(|i| (i * 31 % 251) as u8).collect();
    std::fs::write(&src, &bytes).unwrap();
    let copies = || CHUNKED_COPIES.with(|c| c.get());
    let before = copies();
    RealFs.copy_no_replace(&src, &base.join("moved.bin")).unwrap();
    assert_eq!(copies(), before + 1, "copy_no_replace copies through copy_in_chunks");
    copy_verified(&src, &base.join("imported.bin"), None).unwrap();
    assert_eq!(copies(), before + 2, "copy_verified copies through copy_in_chunks");
    for name in ["moved.bin", "imported.bin"] {
        assert!(std::fs::read(base.join(name)).unwrap() == bytes, "{name}: the copy differs");
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// A copy that fails while writing, or comes out different, leaves nothing behind and keeps the
/// source; nothing is catalogued.
#[test]
fn a_failed_or_corrupt_copy_keeps_the_source() {
    for fault in [Fault::FailWrite, Fault::Corrupt] {
        let base = temp_dir(&format!("fail-{fault:?}"));
        let (card, dest) = (base.join("card"), base.join("out"));
        write_png(&card.join("a.png"), 1);
        std::fs::write(card.join("a.xmp"), xmp(2)).unwrap();
        let bytes = std::fs::read(card.join("a.png")).unwrap();
        let mut s = session();
        inject(fault);
        let r = import_move(&mut s, &[&card], &dest, json!({"organize": "flat"}));
        inject(Fault::None);
        assert_eq!(len(&r, "failed"), 1, "{fault:?}: {r}");
        assert_eq!(len(&r, "moved"), 0, "{fault:?}: {r}");
        assert_eq!(s.catalog.len(), 0);
        assert_eq!(std::fs::read(card.join("a.png")).unwrap(), bytes, "{fault:?}: source intact");
        assert!(card.join("a.xmp").is_file());
        assert_eq!(files_under(&dest), Vec::<String>::new(), "{fault:?}: no partial copy left");
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Issue #96: Import → Copy used a plain unverified copy (and check-then-copy naming that could
/// replace a file). It now gets the same verified copy as Move: a copy that fails or comes out
/// different is removed and reported as a failed import, nothing is catalogued, and the card
/// is untouched; a good copy never replaces an existing file.
#[test]
fn copy_import_verifies_each_copy() {
    let import_copy = |s: &mut Session, card: &Path, dest: &Path| {
        s.execute(
            "library.import",
            &json!({"paths": [card.to_string_lossy()], "mode": "copy", "destination": dest.to_string_lossy(), "organize": "flat"}),
        )
        .unwrap()
    };
    for fault in [Fault::FailWrite, Fault::Corrupt] {
        let base = temp_dir(&format!("copyfail-{fault:?}"));
        let (card, dest) = (base.join("card"), base.join("out"));
        write_png(&card.join("a.png"), 3);
        let bytes = std::fs::read(card.join("a.png")).unwrap();
        let mut s = session();
        inject(fault);
        let r = import_copy(&mut s, &card, &dest);
        inject(Fault::None);
        assert_eq!(len(&r, "failed"), 1, "{fault:?}: {r}");
        assert_eq!(len(&r, "imported"), 0, "{fault:?}: {r}");
        assert!(r.to_string().contains("the original is untouched"), "{r}");
        assert_eq!(s.catalog.len(), 0);
        assert_eq!(std::fs::read(card.join("a.png")).unwrap(), bytes, "{fault:?}: source intact");
        assert_eq!(files_under(&dest), Vec::<String>::new(), "{fault:?}: no bad copy left");
        let _ = std::fs::remove_dir_all(&base);
    }
    // a good copy: verified, and a taken name gets -1 instead of being replaced
    let base = temp_dir("copyok");
    let (card, dest) = (base.join("card"), base.join("out"));
    write_png(&card.join("a.png"), 4);
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("a.png"), b"someone else's file").unwrap();
    let mut s = session();
    let r = import_copy(&mut s, &card, &dest);
    assert_eq!(len(&r, "imported"), 1, "{r}");
    assert_eq!(std::fs::read(dest.join("a.png")).unwrap(), b"someone else's file");
    assert_eq!(std::fs::read(dest.join("a-1.png")).unwrap(), std::fs::read(card.join("a.png")).unwrap());
    let _ = std::fs::remove_dir_all(&base);
}

/// Copying a proven camera exposure into a flat destination must assign one
/// shared collision suffix to the RAW and JPEG, without identifying unrelated
/// roots by their filename. These are real authored files and actual imports.
struct CopyPairFixture {
    base: PathBuf,
    paths: [PathBuf; 4],
    sizes: [u64; 4],
}

const COPY_PAIR_DATES: [&str; 2] = ["2026-01-01T11:00:00", "2026-01-02T11:00:00"];
const COPY_PAIR_DIMS: [(usize, usize); 2] = [(120, 80), (96, 64)];

fn copy_pair_metadata(when: &str) -> lightcraft_meta::Metadata {
    lightcraft_meta::Metadata {
        make: Some("Teststrip authored".into()),
        model: Some("Ingest pair probe".into()),
        capture_time: lightcraft_meta::DateTime::parse_iso(when),
        ..Default::default()
    }
}

fn write_copy_pair_jpeg(path: &Path, (w, h): (usize, usize), seed: u8, when: &str) {
    let data: Vec<[u8; 4]> = (0..w * h).map(|i| [((i % w) * 3 % 251) as u8, ((i / w) * 5 % 251) as u8, seed, 255]).collect();
    let img = lightcraft_raster::Rgba8 { width: w, height: h, data };
    let exif = lightcraft_meta::write_exif(&copy_pair_metadata(when));
    let meta = lightcraft_codecs::EncodeMeta { exif: Some(exif.as_slice()), ..Default::default() };
    let bytes = lightcraft_codecs::encode_jpeg(&lightcraft_codecs::EncodeImage::rgba8(&img), 90, Default::default(), &meta).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn write_copy_pair(root: &Path, index: usize) -> [PathBuf; 2] {
    write_copy_pair_capture(root, index, COPY_PAIR_DIMS[index], COPY_PAIR_DATES[index])
}

fn write_copy_pair_capture(root: &Path, index: usize, (w, h): (usize, usize), when: &str) -> [PathBuf; 2] {
    std::fs::create_dir_all(root).unwrap();
    let raw = root.join("IMG_0001.DNG");
    let jpg = root.join("IMG_0001.JPG");
    let pixels = (0..w * h).map(|i| (512 + (i % w * 17 + i / w * 23 + index * 791 + (i % 2) * 1171) % 14000) as u16).collect();
    let dng = crate::tests_xmp::synthetic_dng_of(w, h, "RGGB", pixels, None, copy_pair_metadata(when));
    std::fs::write(&raw, dng).unwrap();
    write_copy_pair_jpeg(&jpg, (w, h), 55 + index as u8 * 73, when);
    [raw, jpg]
}

impl CopyPairFixture {
    fn new(tag: &str) -> Self {
        let base = std::fs::canonicalize(temp_dir(tag)).unwrap();
        let [a_raw, a_jpg] = write_copy_pair(&base.join("root-A"), 0);
        let [b_raw, b_jpg] = write_copy_pair(&base.join("root-B"), 1);
        let paths = [a_raw, a_jpg, b_raw, b_jpg];
        let sizes = std::array::from_fn(|i| std::fs::metadata(&paths[i]).unwrap().len());
        assert!(sizes.iter().all(|&n| n > 0));
        assert!(sizes.iter().sum::<u64>() < 1_000_000);
        Self { base, paths, sizes }
    }

    fn roots(&self) -> [PathBuf; 2] {
        [self.base.join("root-A"), self.base.join("root-B")]
    }

    fn assert_source_paths_and_sizes(&self) {
        for (i, path) in self.paths.iter().enumerate() {
            let m = std::fs::symlink_metadata(path).unwrap();
            assert!(m.is_file());
            assert_eq!(m.len(), self.sizes[i], "{path:?}");
        }
        for root in self.roots() {
            assert_eq!(files_under(&root), ["IMG_0001.DNG", "IMG_0001.JPG"]);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct CopyPairRecord {
    id: lightcraft_catalog::PhotoId,
    path: PathBuf,
}

fn copy_pair_session(lib: &Path) -> Session {
    let mut s = session();
    s.open_library(lib, false).unwrap();
    assert!(s.has_open(lib));
    s.execute("library.xmpPreferences", &json!({"autoWrite":false})).unwrap();
    s.execute("reads.pause", &json!({"on":true})).unwrap();
    s
}

fn copy_pair_account(s: &mut Session) -> Value {
    let a = s.execute("library.account", &json!({})).unwrap();
    assert_eq!(a["originalFiles"], 4);
    assert_eq!(a["hiddenByFilters"], 0);
    assert_eq!(a["photos"].as_u64().unwrap() + a["companionsFolded"].as_u64().unwrap(), 4);
    a
}

fn copy_pair_records(s: &Session, f: &CopyPairFixture, dest: Option<&Path>) -> [CopyPairRecord; 4] {
    use lightcraft_catalog::{CaptureProvenance, MediaKind};
    assert_eq!(s.catalog.len(), 4);
    std::array::from_fn(|i| {
        let root = i / 2;
        let kind = if i % 2 == 0 { MediaKind::Raw } else { MediaKind::Image };
        let mut found = s.catalog.photos().filter(|p| p.kind == kind && p.captured.as_deref() == Some(COPY_PAIR_DATES[root]));
        let p = found.next().unwrap();
        assert!(found.next().is_none(), "source acquisition and media kind are unique");
        assert_eq!(p.capture_provenance, CaptureProvenance::RecordedMetadata);
        assert_eq!(p.meta.camera, "Teststrip authored Ingest pair probe");
        assert_eq!((p.width as usize, p.height as usize), COPY_PAIR_DIMS[root]);
        assert_eq!(p.format, if i % 2 == 0 { "DNG" } else { "JPEG" });
        assert_eq!(p.file_size, f.sizes[i]);
        assert!(!p.deleted && p.copy_of.is_none());
        let path = PathBuf::from(p.library_file().unwrap());
        let m = std::fs::symlink_metadata(&path).unwrap();
        assert!(m.is_file());
        assert_eq!(m.len(), f.sizes[i]);
        assert_eq!(p.file_name, path.file_name().unwrap().to_str().unwrap());
        if let Some(dest) = dest {
            assert_eq!(path.parent(), Some(dest), "{path:?}");
        } else {
            assert_eq!(path, f.paths[i]);
        }
        CopyPairRecord { id: p.id, path }
    })
}

const COPY_PAIR_MARKS: [(&str, u8, &str); 4] = [("pick", 4, "Blue"), ("reject", 1, "Red"), ("pick", 5, "Green"), ("reject", 2, "Yellow")];

fn copy_pair_assert_marks(s: &Session, rows: &[CopyPairRecord; 4], marked: bool) {
    use lightcraft_catalog::Flag;
    for (i, row) in rows.iter().enumerate() {
        let p = s.catalog.photo(row.id).unwrap();
        let (flag, rating, label) = COPY_PAIR_MARKS[i];
        let label = s.catalog.label_from_name(label);
        assert!(label.is_some());
        let wanted =
            if marked { (if flag == "pick" { Flag::Pick } else { Flag::Reject }, rating, label, false) } else { (Flag::None, 0, None, false) };
        assert_eq!((p.flag, p.rating, p.label, p.deleted), wanted, "{:?}", row.id);
    }
}

fn copy_pair_mark_separately(s: &mut Session, rows: &[CopyPairRecord; 4]) {
    s.execute("library.pairs", &json!({"on":false})).unwrap();
    assert!(!s.catalog.settings().pairs);
    for (i, row) in rows.iter().enumerate() {
        let (flag, rating, label) = COPY_PAIR_MARKS[i];
        s.execute("photo.flag", &json!({"id":row.id.0,"flag":flag})).unwrap();
        s.execute("photo.rate", &json!({"id":row.id.0,"rating":rating})).unwrap();
        s.execute("photo.label", &json!({"ids":[row.id.0],"label":label.to_lowercase()})).unwrap();
    }
    copy_pair_assert_marks(s, rows, true);
    s.execute("library.pairs", &json!({"on":true})).unwrap();
    assert!(s.catalog.settings().pairs);
    copy_pair_assert_marks(s, rows, true);
}

fn assert_copy_pair_groups(s: &mut Session, rows: &[CopyPairRecord; 4]) {
    let account = copy_pair_account(s);
    assert_eq!(account["photos"], 2, "same-source pairs were separated: {rows:?}");
    assert_eq!(account["companionsFolded"], 2);
    for pair in rows.as_chunks::<2>().0 {
        let (raw, jpg) = (&pair[0], &pair[1]);
        assert_eq!(raw.path.parent(), jpg.path.parent());
        assert_eq!(raw.path.file_stem(), jpg.path.file_stem(), "paired destination suffix must be shared");
        assert_eq!(s.catalog.companion_of(raw.id), None);
        assert_eq!(s.catalog.companion_of(jpg.id), Some(raw.id));
        assert_eq!(s.catalog.companions(raw.id), &[jpg.id]);
        assert!(s.catalog.companions(jpg.id).is_empty());
    }
    assert_ne!(rows[0].id, rows[2].id);
}

fn copy_pair_import(s: &mut Session, paths: &[PathBuf], dest: &Path) -> Value {
    s.execute("library.import", &json!({"paths":paths,"mode":"copy","destination":dest,"organize":"flat"})).unwrap()
}

fn copy_pair_assert_repeat(report: &Value, f: &CopyPairFixture, rows: &[CopyPairRecord; 4]) {
    assert_eq!(len(report, "imported"), 0, "{report}");
    assert_eq!(len(report, "failed"), 0, "{report}");
    assert_eq!(len(report, "duplicates"), 4, "{report}");
    let duplicates = report["duplicates"].as_array().unwrap();
    for (i, row) in rows.iter().enumerate() {
        let path = f.paths[i].to_str().unwrap();
        let d = duplicates.iter().find(|d| d["path"] == path).unwrap();
        assert_eq!(d["existing"], row.id.0, "{d}");
        assert_eq!(d["reason"], "content", "{d}");
    }
}

fn copy_pair_inventory(dir: &Path) -> Vec<(String, u64)> {
    files_under(dir)
        .into_iter()
        .map(|name| {
            let m = std::fs::symlink_metadata(dir.join(&name)).unwrap();
            assert!(m.is_file());
            (name, m.len())
        })
        .collect()
}

fn copy_pair_blocked_destination(s: &mut Session, base: &Path) {
    let input = base.join("refusal.JPG");
    write_copy_pair_jpeg(&input, (32, 24), 33, "2026-01-03T12:00:00");
    let blocked = base.join("not-a-directory");
    std::fs::write(&blocked, b"occupied destination path\n").unwrap();
    let input_size = std::fs::metadata(&input).unwrap().len();
    let blocked_size = std::fs::metadata(&blocked).unwrap().len();
    let r = copy_pair_import(s, std::slice::from_ref(&input), &blocked);
    assert_eq!(len(&r, "imported"), 0, "{r}");
    assert_eq!(len(&r, "duplicates"), 0, "{r}");
    assert_eq!(len(&r, "failed"), 1, "{r}");
    assert_eq!(r["failed"][0][0], input.to_str().unwrap());
    assert!(r["failed"][0][1].as_str().unwrap().contains(blocked.to_str().unwrap()), "{r}");
    assert_eq!(std::fs::metadata(&input).unwrap().len(), input_size);
    assert_eq!(std::fs::metadata(&blocked).unwrap().len(), blocked_size);
    assert!(blocked.is_file() && input.is_file());
}

fn exercise_copy_pair_flat(collision: bool) {
    let f = CopyPairFixture::new(if collision { "copy-exposure-jpeg-collision" } else { "copy-exposure-clear" });
    let lib = f.base.join("library");
    let dest = f.base.join("destination");
    std::fs::create_dir_all(&dest).unwrap();
    let sentinel = dest.join("IMG_0001.JPG");
    if collision {
        write_copy_pair_jpeg(&sentinel, (32, 24), 200, "2026-01-04T12:00:00");
    }
    let before = copy_pair_inventory(&dest);
    let mut s = copy_pair_session(&lib);
    let r = copy_pair_import(&mut s, &f.paths, &dest);
    assert_eq!(len(&r, "imported"), 4, "{r}");
    assert_eq!(len(&r, "duplicates"), 0, "{r}");
    assert_eq!(len(&r, "failed"), 0, "{r}");
    let first = copy_pair_records(&s, &f, Some(&dest));
    copy_pair_assert_marks(&s, &first, false);
    let mut expected = before;
    for (i, row) in first.iter().enumerate() {
        expected.push((row.path.file_name().unwrap().to_str().unwrap().to_string(), f.sizes[i]));
    }
    expected.sort();
    // Exact four distinct catalogued destination paths, plus the preexisting
    // JPEG if any. Sizes/names only; no new content-comparison oracle.
    assert_eq!(copy_pair_inventory(&dest), expected);
    f.assert_source_paths_and_sizes();
    copy_pair_mark_separately(&mut s, &first);
    let repeat = copy_pair_import(&mut s, &f.paths, &dest);
    copy_pair_assert_repeat(&repeat, &f, &first);
    if collision {
        copy_pair_blocked_destination(&mut s, &f.base);
    }
    assert_eq!(copy_pair_records(&s, &f, Some(&dest)), first);
    copy_pair_assert_marks(&s, &first, true);
    assert_eq!(copy_pair_inventory(&dest), expected);
    f.assert_source_paths_and_sizes();
    let warm = copy_pair_account(&mut s);
    s.close_library().unwrap();
    drop(s);
    let mut cold = copy_pair_session(&lib);
    assert!(cold.catalog.settings().pairs);
    assert_eq!(copy_pair_records(&cold, &f, Some(&dest)), first);
    copy_pair_assert_marks(&cold, &first, true);
    assert_eq!(copy_pair_inventory(&dest), expected);
    f.assert_source_paths_and_sizes();
    let after = copy_pair_account(&mut cold);
    for key in ["photos", "companionsFolded", "originalFiles", "picked", "rejected", "undecided"] {
        assert_eq!(warm[key], after[key], "cold reopen must retain exposure and decision account: {key}");
    }
    // This is the desired behavior gate, deliberately after all custody,
    // repeat, blocked-destination, independent-mark and cold checks. The
    // asymmetric destination can split both proven pairs in the old build.
    assert_copy_pair_groups(&mut cold, &first);
    // In the clear lane the existing first-free-name rule is unchanged.
    // With the one preexisting JPEG, reserve one shared suffix per family.
    let expected_names = if collision {
        ["IMG_0001-1.DNG", "IMG_0001-1.JPG", "IMG_0001-2.DNG", "IMG_0001-2.JPG"]
    } else {
        ["IMG_0001.DNG", "IMG_0001.JPG", "IMG_0001-1.DNG", "IMG_0001-1.JPG"]
    };
    assert_eq!(first.each_ref().map(|row| row.path.file_name().unwrap().to_str().unwrap()), expected_names);
    cold.close_library().unwrap();
    let _ = std::fs::remove_dir_all(&f.base);
}

#[test]
fn flat_copy_same_named_exposures_into_clear_destination_keeps_groups() {
    exercise_copy_pair_flat(false);
}

#[test]
fn flat_copy_asymmetric_jpeg_name_collision_keeps_both_proven_exposure_groups() {
    exercise_copy_pair_flat(true);
}

#[test]
fn streaming_add_in_place_same_names_in_distinct_roots_keeps_source_exposures() {
    let f = CopyPairFixture::new("add-exposure-same-names");
    let lib = f.base.join("library");
    let mut s = copy_pair_session(&lib);
    let r = s.execute("ingest.start", &json!({"paths":f.roots(),"wait":true})).unwrap();
    let receipt = s.execute("ingest.report", &json!({"id":r["id"],"format":"json"})).unwrap();
    assert_eq!(receipt["found"], 4, "{receipt}");
    assert_eq!(receipt["added"], 4, "{receipt}");
    assert_eq!(receipt["here"], 0, "{receipt}");
    assert_eq!(receipt["refused"], 0, "{receipt}");
    let rows = copy_pair_records(&s, &f, None);
    copy_pair_assert_marks(&s, &rows, false);
    assert_copy_pair_groups(&mut s, &rows);
    f.assert_source_paths_and_sizes();
    s.close_library().unwrap();
    let _ = std::fs::remove_dir_all(&f.base);
}

/// Both source folders contain genuinely distinct exposures but all
/// capture/geometry/camera metadata is identical. Their owner mapping comes
/// from each explicit root's import receipt, never name, timestamp or shape.
const SAME_PAIR_DATE: &str = "2026-01-07T11:33:05";
const SAME_PAIR_DIM: (usize, usize) = (320, 240);

fn same_capture_pair_records(s: &Session, f: &CopyPairFixture, dest: &Path, ids: [lightcraft_catalog::PhotoId; 4]) -> [CopyPairRecord; 4] {
    use lightcraft_catalog::{CaptureProvenance, MediaKind};
    assert_eq!(s.catalog.len(), 4);
    let mut unique = ids;
    unique.sort_by_key(|id| id.0);
    assert!(unique.windows(2).all(|w| w[0] != w[1]));
    std::array::from_fn(|i| {
        let p = s.catalog.photo(ids[i]).unwrap();
        assert_eq!(p.kind, if i % 2 == 0 { MediaKind::Raw } else { MediaKind::Image });
        assert_eq!(p.captured.as_deref(), Some(SAME_PAIR_DATE));
        assert_eq!(p.capture_provenance, CaptureProvenance::RecordedMetadata);
        assert_eq!(p.meta.camera, "Teststrip authored Ingest pair probe");
        assert_eq!((p.width as usize, p.height as usize), SAME_PAIR_DIM);
        assert_eq!(p.format, if i % 2 == 0 { "DNG" } else { "JPEG" });
        assert_eq!(p.file_size, f.sizes[i]);
        assert!(!p.deleted && p.copy_of.is_none());
        let path = PathBuf::from(p.library_file().unwrap());
        assert_eq!(path.parent(), Some(dest));
        assert_eq!(p.file_name, path.file_name().unwrap().to_str().unwrap());
        let m = std::fs::symlink_metadata(&path).unwrap();
        assert!(m.is_file());
        assert_eq!(m.len(), f.sizes[i]);
        CopyPairRecord { id: p.id, path }
    })
}

// Repeat each completed source-root receipt independently. Fixed four-element
// arrays guarantee that partitioning into pairs leaves no remainder.
fn same_capture_pair_assert_repeat(s: &mut Session, f: &CopyPairFixture, first: &[CopyPairRecord; 4], dest: &Path) {
    for (source_pair, rows) in f.paths.as_chunks::<2>().0.iter().zip(first.as_chunks::<2>().0) {
        let r = copy_pair_import(s, source_pair, dest);
        assert_eq!(len(&r, "imported"), 0, "{r}");
        assert_eq!(len(&r, "failed"), 0, "{r}");
        assert_eq!(len(&r, "duplicates"), 2, "{r}");
        for (path, row) in source_pair.iter().zip(rows) {
            let d = r["duplicates"].as_array().unwrap().iter().find(|d| d["path"] == path.to_str().unwrap()).unwrap();
            assert_eq!(d["existing"], row.id.0, "{d}");
            assert_eq!(d["reason"], "content", "{d}");
        }
    }
}

#[test]
fn flat_copy_sequential_same_capture_metadata_never_folds_across_source_receipts() {
    use lightcraft_catalog::{MediaKind, PhotoId};
    let base = std::fs::canonicalize(temp_dir("copy-sequential-same-capture-collision")).unwrap();
    let [a_raw, a_jpg] = write_copy_pair_capture(&base.join("root-A"), 0, SAME_PAIR_DIM, SAME_PAIR_DATE);
    let [b_raw, b_jpg] = write_copy_pair_capture(&base.join("root-B"), 1, SAME_PAIR_DIM, SAME_PAIR_DATE);
    let paths = [a_raw, a_jpg, b_raw, b_jpg];
    let sizes = std::array::from_fn(|i| std::fs::metadata(&paths[i]).unwrap().len());
    assert!(sizes.iter().all(|&n| n > 0));
    assert!(sizes.iter().sum::<u64>() < 1_000_000);
    let f = CopyPairFixture { base, paths, sizes };
    let lib = f.base.join("library");
    let dest = f.base.join("destination");
    std::fs::create_dir_all(&dest).unwrap();
    write_copy_pair_jpeg(&dest.join("IMG_0001.JPG"), (32, 24), 200, "2026-01-04T12:00:00");
    let mut expected_inventory = copy_pair_inventory(&dest);
    let mut s = copy_pair_session(&lib);
    let mut ids = Vec::new();
    for source_pair in f.paths.as_chunks::<2>().0 {
        // Separate completed receipts provide the source-root identity;
        // the catalog's current location and metadata cannot distinguish them.
        let r = copy_pair_import(&mut s, source_pair, &dest);
        assert_eq!(len(&r, "imported"), 2, "{r}");
        assert_eq!(len(&r, "duplicates"), 0, "{r}");
        assert_eq!(len(&r, "failed"), 0, "{r}");
        let imported: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
        for kind in [MediaKind::Raw, MediaKind::Image] {
            let mut matching = imported.iter().copied().filter(|id| s.catalog.photo(*id).unwrap().kind == kind);
            ids.push(matching.next().unwrap());
            assert!(matching.next().is_none(), "one exact physical original per media kind: {r}");
        }
        assert_eq!(s.catalog.len(), ids.len());
    }
    let ids: [PhotoId; 4] = ids.try_into().unwrap();
    let first = same_capture_pair_records(&s, &f, &dest, ids);
    let initial_account = copy_pair_account(&mut s);
    // Observe the first derived folding before any mark toggle, but defer
    // failing the desired behavior until all custody and cold controls pass.
    let initial_parents = ids.map(|id| s.catalog.companion_of(id));
    eprintln!("same-capture receipt A={:?} B={:?}, initial parents={initial_parents:?}", &ids[..2], &ids[2..]);
    copy_pair_assert_marks(&s, &first, false);
    for (i, row) in first.iter().enumerate() {
        expected_inventory.push((row.path.file_name().unwrap().to_str().unwrap().to_string(), f.sizes[i]));
    }
    expected_inventory.sort();
    assert_eq!(copy_pair_inventory(&dest), expected_inventory);
    f.assert_source_paths_and_sizes();
    copy_pair_mark_separately(&mut s, &first);
    same_capture_pair_assert_repeat(&mut s, &f, &first, &dest);
    copy_pair_blocked_destination(&mut s, &f.base);
    assert_eq!(same_capture_pair_records(&s, &f, &dest, ids), first);
    copy_pair_assert_marks(&s, &first, true);
    assert_eq!(copy_pair_inventory(&dest), expected_inventory);
    f.assert_source_paths_and_sizes();
    let warm = copy_pair_account(&mut s);
    let warm_parents = ids.map(|id| s.catalog.companion_of(id));
    s.close_library().unwrap();
    drop(s);
    let mut cold = copy_pair_session(&lib);
    assert!(cold.catalog.settings().pairs);
    assert_eq!(same_capture_pair_records(&cold, &f, &dest, ids), first);
    copy_pair_assert_marks(&cold, &first, true);
    assert_eq!(copy_pair_inventory(&dest), expected_inventory);
    f.assert_source_paths_and_sizes();
    let after = copy_pair_account(&mut cold);
    let cold_parents = ids.map(|id| cold.catalog.companion_of(id));
    eprintln!("same-capture receipt warm parents={warm_parents:?}, cold parents={cold_parents:?}");
    for key in ["photos", "companionsFolded", "originalFiles", "picked", "rejected", "undecided"] {
        assert_eq!(warm[key], after[key], "{key}");
    }
    // This deliberately asserts positive safety, not a fixture-specific
    // number of photos: no RAW/JPEG may fold across explicit source receipts.
    // Old independent suffixing attached A's rejected JPG to B's picked RAW.
    for (label, parents) in [("initial", initial_parents), ("warm", warm_parents), ("cold", cold_parents)] {
        assert_eq!(parents, [None, Some(ids[0]), None, Some(ids[2])], "{label}: wrong source receipt companion mapping; originals={first:?}");
    }
    assert_eq!(initial_account["photos"], 2);
    assert_eq!(initial_account["companionsFolded"], 2);
    assert_copy_pair_groups(&mut cold, &first);
    assert_eq!(
        first.each_ref().map(|row| row.path.file_name().unwrap().to_str().unwrap()),
        ["IMG_0001-1.DNG", "IMG_0001-1.JPG", "IMG_0001-2.DNG", "IMG_0001-2.JPG"]
    );
    cold.close_library().unwrap();
    let _ = std::fs::remove_dir_all(&f.base);
}

/// A lone copied RAW is not a verified mate of a previously added foreign
/// JPEG, even when their filename, recorded camera/time and dimensions agree.
fn exercise_unpaired_copy_foreign_jpeg(same_folder: bool) {
    use lightcraft_catalog::{CaptureProvenance, Flag, MediaKind, PhotoId};
    let base = std::fs::canonicalize(temp_dir(if same_folder { "copy-lone-raw-foreign-jpeg" } else { "copy-lone-raw-separate-jpeg" })).unwrap();
    let lib = base.join("library");
    let source = base.join("source");
    let dest = base.join("destination");
    let foreign = if same_folder { dest.clone() } else { base.join("foreign") };
    for dir in [&source, &dest, &foreign] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let raw = source.join("IMG_0001.DNG");
    let jpg = foreign.join("IMG_0001.JPG");
    let (w, h) = SAME_PAIR_DIM;
    let pixels = (0..w * h).map(|i| (512 + (i % w * 17 + i / w * 23 + 179 * 791 + (i % 2) * 1171) % 14000) as u16).collect();
    std::fs::write(&raw, crate::tests_xmp::synthetic_dng_of(w, h, "RGGB", pixels, None, copy_pair_metadata(SAME_PAIR_DATE))).unwrap();
    write_copy_pair_jpeg(&jpg, SAME_PAIR_DIM, 29, SAME_PAIR_DATE);
    let raw_size = std::fs::metadata(&raw).unwrap().len();
    let jpg_size = std::fs::metadata(&jpg).unwrap().len();
    assert!(raw_size > 0 && jpg_size > 0 && raw_size + jpg_size < 1_000_000);
    let dest_before = copy_pair_inventory(&dest);
    assert!(!dest.join("IMG_0001.DNG").exists(), "no same-extension filename collision");
    assert_eq!(dest_before.len(), if same_folder { 1 } else { 0 });

    let single_id = |r: &Value| {
        assert_eq!(len(r, "imported"), 1, "{r}");
        assert_eq!(len(r, "failed"), 0, "{r}");
        assert_eq!(len(r, "duplicates"), 0, "{r}");
        PhotoId(r["imported"][0].as_u64().unwrap())
    };
    let mark = |s: &mut Session, id: PhotoId, flag: &str, rating: u8, label: &str| {
        s.execute("photo.flag", &json!({"id":id.0,"flag":flag})).unwrap();
        s.execute("photo.rate", &json!({"id":id.0,"rating":rating})).unwrap();
        s.execute("photo.label", &json!({"ids":[id.0],"label":label})).unwrap();
    };
    let assert_jpg_mark = |s: &Session, id: PhotoId| {
        let p = s.catalog.photo(id).unwrap();
        let red = s.catalog.label_from_name("Red");
        assert!(red.is_some());
        assert_eq!((p.flag, p.rating, p.label, p.deleted), (Flag::Reject, 1, red, false));
    };
    let mut s = copy_pair_session(&lib);
    s.execute("library.pairs", &json!({"on":false})).unwrap();
    let added = s.execute("library.import", &json!({"paths":[&jpg],"mode":"add"})).unwrap();
    let jpg_id = single_id(&added);
    let p = s.catalog.photo(jpg_id).unwrap();
    assert_eq!(s.catalog.len(), 1);
    assert_eq!(p.kind, MediaKind::Image);
    assert_eq!(Path::new(p.library_file().unwrap()), jpg);
    let account = s.execute("library.account", &json!({})).unwrap();
    assert_eq!(account["originalFiles"], 1);
    assert_eq!(account["photos"], 1);
    assert_eq!(account["companionsFolded"], 0);
    mark(&mut s, jpg_id, "reject", 1, "red");
    assert_jpg_mark(&s, jpg_id);
    assert_eq!(copy_pair_inventory(&dest), dest_before);
    s.close_library().unwrap();
    drop(s);

    // This is a later owner and a single-file copy receipt, not the second
    // member of a claimed source-family batch.
    let mut s = copy_pair_session(&lib);
    assert_eq!(s.catalog.len(), 1);
    assert_jpg_mark(&s, jpg_id);
    s.execute("library.pairs", &json!({"on":false})).unwrap();
    let copied = copy_pair_import(&mut s, std::slice::from_ref(&raw), &dest);
    let raw_id = single_id(&copied);
    assert_ne!(jpg_id, raw_id);
    let ids = [jpg_id, raw_id];
    let records = |s: &Session| {
        assert_eq!(s.catalog.len(), 2);
        let rows: [CopyPairRecord; 2] = std::array::from_fn(|i| {
            let p = s.catalog.photo(ids[i]).unwrap();
            assert_eq!(p.kind, if i == 0 { MediaKind::Image } else { MediaKind::Raw });
            assert_eq!(p.format, if i == 0 { "JPEG" } else { "DNG" });
            assert_eq!(p.captured.as_deref(), Some(SAME_PAIR_DATE));
            assert_eq!(p.capture_provenance, CaptureProvenance::RecordedMetadata);
            assert_eq!(p.meta.camera, "Teststrip authored Ingest pair probe");
            assert_eq!((p.width as usize, p.height as usize), SAME_PAIR_DIM);
            assert_eq!(p.file_size, [jpg_size, raw_size][i]);
            assert!(!p.deleted && p.copy_of.is_none());
            let path = PathBuf::from(p.library_file().unwrap());
            assert_eq!(path.parent(), Some(if i == 0 { foreign.as_path() } else { dest.as_path() }));
            assert_eq!(p.file_name, path.file_name().unwrap().to_str().unwrap());
            let m = std::fs::symlink_metadata(&path).unwrap();
            assert!(m.is_file());
            assert_eq!(m.len(), p.file_size);
            CopyPairRecord { id: p.id, path }
        });
        assert_eq!(rows[0].path, jpg);
        assert_ne!(rows[0].path, rows[1].path);
        rows
    };
    let account = |s: &mut Session| {
        let a = s.execute("library.account", &json!({})).unwrap();
        assert_eq!(a["originalFiles"], 2);
        assert_eq!(a["hiddenByFilters"], 0);
        assert_eq!(a["photos"].as_u64().unwrap() + a["companionsFolded"].as_u64().unwrap(), 2);
        a
    };
    let assert_marks = |s: &Session| {
        assert_jpg_mark(s, jpg_id);
        let p = s.catalog.photo(raw_id).unwrap();
        let green = s.catalog.label_from_name("Green");
        assert!(green.is_some());
        assert_eq!((p.flag, p.rating, p.label, p.deleted), (Flag::Pick, 5, green, false));
    };
    let first = records(&s);
    let before_mark = s.catalog.photo(raw_id).unwrap();
    assert_eq!((before_mark.flag, before_mark.rating, before_mark.label), (Flag::None, 0, None));
    mark(&mut s, raw_id, "pick", 5, "green");
    assert_marks(&s);
    s.execute("library.pairs", &json!({"on":true})).unwrap();
    assert!(s.catalog.settings().pairs);
    assert_marks(&s);
    let warm = account(&mut s);
    let warm_parents = ids.map(|id| s.catalog.companion_of(id));
    let warm_members = ids.map(|id| s.catalog.companions(id).to_vec());
    let mut expected = dest_before;
    expected.push((first[1].path.file_name().unwrap().to_str().unwrap().into(), raw_size));
    expected.sort();
    let assert_paths = || {
        assert_eq!(copy_pair_inventory(&dest), expected);
        assert_eq!(copy_pair_inventory(&source), [(String::from("IMG_0001.DNG"), raw_size)]);
        assert_eq!(std::fs::symlink_metadata(&jpg).unwrap().len(), jpg_size);
        assert!(std::fs::symlink_metadata(&jpg).unwrap().is_file());
        if !same_folder {
            assert_eq!(copy_pair_inventory(&foreign), [(String::from("IMG_0001.JPG"), jpg_size)]);
        }
    };
    assert_paths();
    s.close_library().unwrap();
    drop(s);

    let mut cold = copy_pair_session(&lib);
    assert!(cold.catalog.settings().pairs);
    assert_eq!(records(&cold), first);
    assert_marks(&cold);
    assert_paths();
    let after = account(&mut cold);
    let cold_parents = ids.map(|id| cold.catalog.companion_of(id));
    let cold_members = ids.map(|id| cold.catalog.companions(id).to_vec());
    for key in ["photos", "companionsFolded", "originalFiles", "picked", "rejected", "undecided"] {
        assert_eq!(warm[key], after[key], "{key}");
    }
    assert_eq!(warm_parents, cold_parents);
    assert_eq!(warm_members, cold_members);
    eprintln!(
        "independent foreign Add={jpg_id:?} lone Copy={raw_id:?} same folder={same_folder}: parents={cold_parents:?}, members={cold_members:?}, account={after}"
    );
    // Late desired guard. The physically separate control must pass first.
    // In the old same-folder lane the picked RAW acquires the rejected JPEG.
    // No linked action is exercised on the wrong group.
    assert_eq!(cold_parents, [None, None], "independent import receipts must not become companion identities; {first:?}");
    assert!(cold_members.iter().all(Vec::is_empty));
    assert_eq!(after["photos"], 2);
    assert_eq!(after["companionsFolded"], 0);
    cold.close_library().unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn flat_copy_of_unpaired_raw_never_folds_with_independently_added_foreign_jpeg() {
    exercise_unpaired_copy_foreign_jpeg(false);
    exercise_unpaired_copy_foreign_jpeg(true);
}

fn later_foreign_add_records(
    s: &Session,
    ids: [lightcraft_catalog::PhotoId; 2],
    sizes: [u64; 2],
    folders: [&Path; 2],
    jpg: &Path,
) -> [CopyPairRecord; 2] {
    use lightcraft_catalog::{CaptureProvenance, MediaKind};
    assert_eq!(s.catalog.len(), 2);
    let rows: [CopyPairRecord; 2] = std::array::from_fn(|i| {
        let p = s.catalog.photo(ids[i]).unwrap();
        assert_eq!(p.kind, if i == 0 { MediaKind::Image } else { MediaKind::Raw });
        assert_eq!(p.format, if i == 0 { "JPEG" } else { "DNG" });
        assert_eq!(p.captured.as_deref(), Some(SAME_PAIR_DATE));
        assert_eq!(p.capture_provenance, CaptureProvenance::RecordedMetadata);
        assert_eq!(p.meta.camera, "Teststrip authored Ingest pair probe");
        assert_eq!((p.width as usize, p.height as usize), SAME_PAIR_DIM);
        assert_eq!(p.file_size, sizes[i]);
        assert!(!p.deleted && p.copy_of.is_none());
        let path = PathBuf::from(p.library_file().unwrap());
        assert_eq!(path.parent(), Some(folders[i]));
        assert_eq!(p.file_name, path.file_name().unwrap().to_str().unwrap());
        let m = std::fs::symlink_metadata(&path).unwrap();
        assert!(m.is_file());
        assert_eq!(m.len(), p.file_size);
        CopyPairRecord { id: p.id, path }
    });
    assert_eq!(rows[0].path.as_path(), jpg);
    assert_ne!(rows[0].path, rows[1].path);
    rows
}

fn assert_later_foreign_add_paths(folders: [&Path; 3], expected: &[(String, u64)], jpg: &Path, jpg_name: &str, sizes: [u64; 2], same_folder: bool) {
    let [dest, source, foreign] = folders;
    let [jpg_size, raw_size] = sizes;
    assert_eq!(copy_pair_inventory(dest).as_slice(), expected);
    assert_eq!(copy_pair_inventory(source), [(String::from("IMG_0001.DNG"), raw_size)]);
    assert_eq!(std::fs::symlink_metadata(jpg).unwrap().len(), jpg_size);
    assert!(std::fs::symlink_metadata(jpg).unwrap().is_file());
    if !same_folder {
        assert_eq!(copy_pair_inventory(foreign), [(jpg_name.to_owned(), jpg_size)]);
    }
}

struct LaterForeignFixture {
    base: PathBuf,
    lib: PathBuf,
    source: PathBuf,
    dest: PathBuf,
    foreign: PathBuf,
    raw: PathBuf,
    raw_size: u64,
    same_folder: bool,
}

struct LaterForeignCopy {
    raw_id: lightcraft_catalog::PhotoId,
    copied_path: PathBuf,
    jpg: PathBuf,
    jpg_name: String,
    dest_before: Vec<(String, u64)>,
}

struct LaterForeignPublication {
    jpg_size: u64,
    expected: Vec<(String, u64)>,
}

struct LaterForeignWarm {
    ids: [lightcraft_catalog::PhotoId; 2],
    first: [CopyPairRecord; 2],
    account: Value,
    parents: [Option<lightcraft_catalog::PhotoId>; 2],
    members: [Vec<lightcraft_catalog::PhotoId>; 2],
}

fn later_foreign_fixture(same_folder: bool) -> LaterForeignFixture {
    let base = std::fs::canonicalize(temp_dir(if same_folder { "lone-copy-then-foreign-add" } else { "lone-copy-then-separate-add" })).unwrap();
    let lib = base.join("library");
    let source = base.join("source");
    let dest = base.join("destination");
    let foreign = if same_folder { dest.clone() } else { base.join("foreign") };
    for dir in [&source, &dest, &foreign] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let raw = source.join("IMG_0001.DNG");
    let (w, h) = SAME_PAIR_DIM;
    let pixels = (0..w * h).map(|i| (512 + (i % w * 17 + i / w * 23 + 211 * 791 + (i % 2) * 1171) % 14000) as u16).collect();
    std::fs::write(&raw, crate::tests_xmp::synthetic_dng_of(w, h, "RGGB", pixels, None, copy_pair_metadata(SAME_PAIR_DATE))).unwrap();
    let raw_size = std::fs::metadata(&raw).unwrap().len();
    assert!(raw_size > 0 && raw_size < 1_000_000);
    assert!(copy_pair_inventory(&dest).is_empty());
    assert!(copy_pair_inventory(&foreign).is_empty());
    LaterForeignFixture { base, lib, source, dest, foreign, raw, raw_size, same_folder }
}

fn later_foreign_single_id(r: &Value) -> lightcraft_catalog::PhotoId {
    assert_eq!(len(r, "imported"), 1, "{r}");
    assert_eq!(len(r, "failed"), 0, "{r}");
    assert_eq!(len(r, "duplicates"), 0, "{r}");
    lightcraft_catalog::PhotoId(r["imported"][0].as_u64().unwrap())
}

fn later_foreign_mark(s: &mut Session, id: lightcraft_catalog::PhotoId, flag: &str, rating: u8, label: &str) {
    s.execute("photo.flag", &json!({"id":id.0,"flag":flag})).unwrap();
    s.execute("photo.rate", &json!({"id":id.0,"rating":rating})).unwrap();
    s.execute("photo.label", &json!({"ids":[id.0],"label":label})).unwrap();
}

fn later_foreign_assert_raw_mark(s: &Session, id: lightcraft_catalog::PhotoId) {
    use lightcraft_catalog::Flag;
    let p = s.catalog.photo(id).unwrap();
    let green = s.catalog.label_from_name("Green");
    assert!(green.is_some());
    assert_eq!((p.flag, p.rating, p.label, p.deleted), (Flag::Pick, 5, green, false));
}

fn later_foreign_assert_both_marks(s: &Session, ids: [lightcraft_catalog::PhotoId; 2]) {
    use lightcraft_catalog::Flag;
    let [jpg_id, raw_id] = ids;
    later_foreign_assert_raw_mark(s, raw_id);
    let p = s.catalog.photo(jpg_id).unwrap();
    let red = s.catalog.label_from_name("Red");
    assert!(red.is_some());
    assert_eq!((p.flag, p.rating, p.label, p.deleted), (Flag::Reject, 1, red, false));
}

fn later_foreign_assert_single_account(s: &mut Session) {
    let account = s.execute("library.account", &json!({})).unwrap();
    assert_eq!(account["originalFiles"], 1);
    assert_eq!(account["photos"], 1);
    assert_eq!(account["companionsFolded"], 0);
}

fn later_foreign_account(s: &mut Session) -> Value {
    let a = s.execute("library.account", &json!({})).unwrap();
    assert_eq!(a["originalFiles"], 2);
    assert_eq!(a["hiddenByFilters"], 0);
    assert_eq!(a["photos"].as_u64().unwrap() + a["companionsFolded"].as_u64().unwrap(), 2);
    a
}

fn later_foreign_initial_copy(f: &LaterForeignFixture) -> LaterForeignCopy {
    use lightcraft_catalog::{CaptureProvenance, MediaKind};
    let mut s = copy_pair_session(&f.lib);
    s.execute("library.pairs", &json!({"on":false})).unwrap();
    let copied = copy_pair_import(&mut s, std::slice::from_ref(&f.raw), &f.dest);
    let raw_id = later_foreign_single_id(&copied);
    let p = s.catalog.photo(raw_id).unwrap();
    assert_eq!(s.catalog.len(), 1);
    assert_eq!(p.kind, MediaKind::Raw);
    assert_eq!(p.captured.as_deref(), Some(SAME_PAIR_DATE));
    assert_eq!(p.capture_provenance, CaptureProvenance::RecordedMetadata);
    assert_eq!(p.meta.camera, "Teststrip authored Ingest pair probe");
    assert_eq!((p.width as usize, p.height as usize), SAME_PAIR_DIM);
    assert_eq!(p.file_size, f.raw_size);
    let copied_path = PathBuf::from(p.library_file().unwrap());
    assert_eq!(copied_path.parent(), Some(f.dest.as_path()));
    let copied_name = copied_path.file_name().unwrap().to_str().unwrap().to_string();
    // Name the later foreign JPEG after the actual published RAW stem, not
    // after a predicted allocator choice. Even renaming every Copy cannot
    // prevent this separately created file from being admitted later.
    let jpg = f.foreign.join(&copied_name).with_extension("JPG");
    let jpg_name = jpg.file_name().unwrap().to_str().unwrap().to_string();
    later_foreign_assert_single_account(&mut s);
    later_foreign_mark(&mut s, raw_id, "pick", 5, "green");
    later_foreign_assert_raw_mark(&s, raw_id);
    let dest_before = copy_pair_inventory(&f.dest);
    assert_eq!(dest_before, [(copied_name, f.raw_size)]);
    assert!(!jpg.exists());
    s.close_library().unwrap();
    drop(s);
    LaterForeignCopy { raw_id, copied_path, jpg, jpg_name, dest_before }
}

fn later_foreign_publish(f: &LaterForeignFixture, copied: &LaterForeignCopy) -> LaterForeignPublication {
    // A different authoring/publication occurs only after the original Copy
    // has finished and its catalog owner has been closed. No allocator at
    // Copy time could have seen this later file.
    assert!(!copied.jpg.exists());
    write_copy_pair_jpeg(&copied.jpg, SAME_PAIR_DIM, 39, SAME_PAIR_DATE);
    let jpg_size = std::fs::metadata(&copied.jpg).unwrap().len();
    assert!(jpg_size > 0 && f.raw_size + jpg_size < 1_000_000);
    let mut expected = copied.dest_before.clone();
    if f.same_folder {
        expected.push((copied.jpg_name.clone(), jpg_size));
    }
    expected.sort();
    assert_eq!(copy_pair_inventory(&f.dest), expected);
    LaterForeignPublication { jpg_size, expected }
}

fn later_foreign_reopen_and_add(f: &LaterForeignFixture, copied: &LaterForeignCopy) -> (Session, [lightcraft_catalog::PhotoId; 2]) {
    let mut s = copy_pair_session(&f.lib);
    assert_eq!(s.catalog.len(), 1);
    later_foreign_assert_raw_mark(&s, copied.raw_id);
    let p = s.catalog.photo(copied.raw_id).unwrap();
    assert_eq!(Path::new(p.library_file().unwrap()), copied.copied_path);
    later_foreign_assert_single_account(&mut s);
    s.execute("library.pairs", &json!({"on":false})).unwrap();
    let added = s.execute("library.import", &json!({"paths":[&copied.jpg],"mode":"add"})).unwrap();
    let jpg_id = later_foreign_single_id(&added);
    assert_ne!(jpg_id, copied.raw_id);
    (s, [jpg_id, copied.raw_id])
}

fn later_foreign_records_of(
    s: &Session,
    f: &LaterForeignFixture,
    copied: &LaterForeignCopy,
    published: &LaterForeignPublication,
    ids: [lightcraft_catalog::PhotoId; 2],
) -> [CopyPairRecord; 2] {
    later_foreign_add_records(s, ids, [published.jpg_size, f.raw_size], [&f.foreign, &f.dest], &copied.jpg)
}

fn later_foreign_assert_paths(f: &LaterForeignFixture, copied: &LaterForeignCopy, published: &LaterForeignPublication) {
    assert_later_foreign_add_paths(
        [&f.dest, &f.source, &f.foreign],
        &published.expected,
        &copied.jpg,
        &copied.jpg_name,
        [published.jpg_size, f.raw_size],
        f.same_folder,
    );
}

fn later_foreign_mark_warm(f: &LaterForeignFixture, copied: &LaterForeignCopy, published: &LaterForeignPublication) -> LaterForeignWarm {
    use lightcraft_catalog::Flag;
    let (mut s, ids) = later_foreign_reopen_and_add(f, copied);
    let jpg_id = ids[0];
    let first = later_foreign_records_of(&s, f, copied, published, ids);
    assert_eq!(first[1].path, copied.copied_path);
    let before_mark = s.catalog.photo(jpg_id).unwrap();
    assert_eq!((before_mark.flag, before_mark.rating, before_mark.label), (Flag::None, 0, None));
    later_foreign_mark(&mut s, jpg_id, "reject", 1, "red");
    later_foreign_assert_both_marks(&s, ids);
    s.execute("library.pairs", &json!({"on":true})).unwrap();
    assert!(s.catalog.settings().pairs);
    later_foreign_assert_both_marks(&s, ids);
    let account = later_foreign_account(&mut s);
    let parents = ids.map(|id| s.catalog.companion_of(id));
    let members = ids.map(|id| s.catalog.companions(id).to_vec());
    later_foreign_assert_paths(f, copied, published);
    s.close_library().unwrap();
    drop(s);
    LaterForeignWarm { ids, first, account, parents, members }
}

fn later_foreign_assert_cold(f: &LaterForeignFixture, copied: &LaterForeignCopy, published: &LaterForeignPublication, warm: &LaterForeignWarm) {
    let mut cold = copy_pair_session(&f.lib);
    assert!(cold.catalog.settings().pairs);
    assert_eq!(later_foreign_records_of(&cold, f, copied, published, warm.ids), warm.first);
    later_foreign_assert_both_marks(&cold, warm.ids);
    later_foreign_assert_paths(f, copied, published);
    let after = later_foreign_account(&mut cold);
    let cold_parents = warm.ids.map(|id| cold.catalog.companion_of(id));
    let cold_members = warm.ids.map(|id| cold.catalog.companions(id).to_vec());
    for key in ["photos", "companionsFolded", "originalFiles", "picked", "rejected", "undecided"] {
        assert_eq!(warm.account[key], after[key], "{key}");
    }
    assert_eq!(warm.parents, cold_parents);
    assert_eq!(warm.members, cold_members);
    let [jpg_id, raw_id] = warm.ids;
    let same_folder = f.same_folder;
    eprintln!(
        "lone Copy={raw_id:?} later foreign Add={jpg_id:?} same folder={same_folder}: parents={cold_parents:?}, members={cold_members:?}, account={after}"
    );
    // Late desired guard. The physically separate control must pass first.
    // In the old same-folder lane the picked RAW acquires the rejected JPEG.
    // No linked action is exercised on the wrong group.
    assert_eq!(cold_parents, [None, None], "later unrelated Add must not become a prior Copy's companion; {:?}", warm.first);
    assert!(cold_members.iter().all(Vec::is_empty));
    assert_eq!(after["photos"], 2);
    assert_eq!(after["companionsFolded"], 0);
    cold.close_library().unwrap();
}

/// A foreign JPEG that appears only after a lone Copy cannot gain source-family
/// identity from a previously published RAW, even with identical metadata.
fn exercise_later_foreign_add_after_lone_copy(same_folder: bool) {
    let f = later_foreign_fixture(same_folder);
    let copied = later_foreign_initial_copy(&f);
    let published = later_foreign_publish(&f, &copied);
    let warm = later_foreign_mark_warm(&f, &copied, &published);
    later_foreign_assert_cold(&f, &copied, &published, &warm);
    let _ = std::fs::remove_dir_all(&f.base);
}

#[test]
fn later_foreign_jpeg_add_never_folds_with_previously_copied_lone_raw() {
    exercise_later_foreign_add_after_lone_copy(false);
    exercise_later_foreign_add_after_lone_copy(true);
}

/// Equal physical marks do not make unrelated import receipts a trusted
/// exposure. A single linked rating must not silently reach the later JPEG.
#[test]
fn linked_rating_on_previously_copied_lone_raw_never_mutates_unrelated_later_jpeg() {
    use lightcraft_catalog::{CaptureProvenance, Flag, MediaKind, PhotoId};
    let base = std::fs::canonicalize(temp_dir("linked-rate-lone-copy-later-foreign-add")).unwrap();
    let lib = base.join("library");
    let source = base.join("source");
    let dest = base.join("destination");
    for dir in [&source, &dest] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let raw = source.join("IMG_0001.DNG");
    let (w, h) = SAME_PAIR_DIM;
    let pixels = (0..w * h).map(|i| (512 + (i % w * 17 + i / w * 23 + 227 * 791 + (i % 2) * 1171) % 14000) as u16).collect();
    std::fs::write(&raw, crate::tests_xmp::synthetic_dng_of(w, h, "RGGB", pixels, None, copy_pair_metadata(SAME_PAIR_DATE))).unwrap();
    let raw_size = std::fs::metadata(&raw).unwrap().len();
    assert!(raw_size > 0 && raw_size < 1_000_000);
    assert!(copy_pair_inventory(&dest).is_empty());
    let single_id = |r: &Value| {
        assert_eq!(len(r, "imported"), 1, "{r}");
        assert_eq!(len(r, "failed"), 0, "{r}");
        assert_eq!(len(r, "duplicates"), 0, "{r}");
        PhotoId(r["imported"][0].as_u64().unwrap())
    };
    let mut s = copy_pair_session(&lib);
    let r = copy_pair_import(&mut s, std::slice::from_ref(&raw), &dest);
    let raw_id = single_id(&r);
    let p = s.catalog.photo(raw_id).unwrap();
    assert_eq!(s.catalog.len(), 1);
    assert_eq!((p.flag, p.rating, p.label, p.deleted), (Flag::None, 0, None, false));
    assert_eq!(p.kind, MediaKind::Raw);
    let raw_path = PathBuf::from(p.library_file().unwrap());
    assert_eq!(raw_path.parent(), Some(dest.as_path()));
    let raw_name = raw_path.file_name().unwrap().to_str().unwrap().to_string();
    let jpg = raw_path.with_extension("JPG");
    assert!(!jpg.exists());
    assert_eq!(copy_pair_inventory(&dest), [(raw_name.clone(), raw_size)]);
    s.close_library().unwrap();
    drop(s);

    // The unrelated authored JPEG comes into existence only after Copy and
    // its owner have finished. Match the actual published stem, not a guess.
    assert!(!jpg.exists());
    write_copy_pair_jpeg(&jpg, SAME_PAIR_DIM, 41, SAME_PAIR_DATE);
    let jpg_size = std::fs::metadata(&jpg).unwrap().len();
    assert!(jpg_size > 0 && raw_size + jpg_size < 1_000_000);
    let mut inventory = vec![(raw_name, raw_size), (jpg.file_name().unwrap().to_str().unwrap().to_string(), jpg_size)];
    inventory.sort();
    let mut s = copy_pair_session(&lib);
    assert_eq!(s.catalog.len(), 1);
    let r = s.execute("library.import", &json!({"paths":[&jpg],"mode":"add"})).unwrap();
    let jpg_id = single_id(&r);
    assert_ne!(raw_id, jpg_id);
    let ids = [raw_id, jpg_id];
    s.execute("library.pairs", &json!({"on":true})).unwrap();
    let records = |s: &Session| {
        assert_eq!(s.catalog.len(), 2);
        for (i, id) in ids.iter().enumerate() {
            let p = s.catalog.photo(*id).unwrap();
            let path = [&raw_path, &jpg][i];
            assert_eq!(p.kind, [MediaKind::Raw, MediaKind::Image][i]);
            assert_eq!(p.format, ["DNG", "JPEG"][i]);
            assert_eq!(p.captured.as_deref(), Some(SAME_PAIR_DATE));
            assert_eq!(p.capture_provenance, CaptureProvenance::RecordedMetadata);
            assert_eq!(p.meta.camera, "Teststrip authored Ingest pair probe");
            assert_eq!((p.width as usize, p.height as usize), SAME_PAIR_DIM);
            assert_eq!(p.file_size, [raw_size, jpg_size][i]);
            assert_eq!(Path::new(p.library_file().unwrap()), path.as_path());
            assert!(!p.deleted && p.copy_of.is_none());
            let m = std::fs::symlink_metadata(path).unwrap();
            assert!(m.is_file());
            assert_eq!(m.len(), p.file_size);
        }
        assert_eq!(copy_pair_inventory(&source), [(String::from("IMG_0001.DNG"), raw_size)]);
        assert_eq!(copy_pair_inventory(&dest), inventory);
        ids.map(|id| {
            let p = s.catalog.photo(id).unwrap();
            (p.flag, p.rating, p.label, p.deleted)
        })
    };
    let before = records(&s);
    assert_eq!(before, [(Flag::None, 0, None, false); 2]);
    s.close_library().unwrap();
    drop(s);

    // Fresh owner means the single rating is the only decision that could
    // generate a new undo step. Single explicit RAW ID, not a complete pair.
    let mut s = copy_pair_session(&lib);
    assert!(s.catalog.settings().pairs);
    assert_eq!(records(&s), before);
    let parents = ids.map(|id| s.catalog.companion_of(id));
    let rated = s.execute("photo.rate", &json!({"id":raw_id.0,"rating":3})).unwrap();
    let after_rating = records(&s);
    let undone = s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(undone["undone"], "Set Rating");
    assert_eq!(records(&s), before);
    s.close_library().unwrap();
    drop(s);
    let mut cold = copy_pair_session(&lib);
    assert!(cold.catalog.settings().pairs);
    assert_eq!(records(&cold), before);
    eprintln!("single rating RAW={raw_id:?}, later Add={jpg_id:?}, parents={parents:?}, result={rated}, actual marks={after_rating:?}");
    // Deliberately after Undo and cold restoration. Old behavior changed two
    // physical ratings; neither the group nor equal marks authorize the JPEG.
    assert_eq!(rated["changed"], 1, "one explicit RAW rating must not expand to an independent receipt");
    assert_eq!(after_rating, [(Flag::None, 3, None, false), before[1]]);
    cold.close_library().unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

struct CataloguedDestinationFixture {
    lib: PathBuf,
    source_a: PathBuf,
    source_b: PathBuf,
    dest: PathBuf,
    holding: PathBuf,
    a: PathBuf,
    b: PathBuf,
    dates: [&'static str; 2],
    dimensions: [(usize, usize); 2],
    sizes: [u64; 2],
    make_missing: bool,
}

struct CataloguedDestinationOld {
    id: lightcraft_catalog::PhotoId,
    path: PathBuf,
    held: PathBuf,
}

struct CataloguedDestinationBefore {
    dest: Vec<(String, u64)>,
    holding: Vec<(String, u64)>,
}

struct CataloguedDestinationWarm {
    receipt: Value,
    new_id: Option<lightcraft_catalog::PhotoId>,
    record: Option<CopyPairRecord>,
    account: Value,
    final_dest: Vec<(String, u64)>,
}

fn catalogued_destination_fixture(make_missing: bool) -> CataloguedDestinationFixture {
    let base =
        std::fs::canonicalize(temp_dir(if make_missing { "copy-missing-owned-destination" } else { "copy-present-owned-destination" })).unwrap();
    let lib = base.join("library");
    let source_a = base.join("source-A");
    let source_b = base.join("source-B");
    let dest = base.join("destination");
    let holding = base.join("holding");
    for dir in [&source_a, &source_b, &dest, &holding] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let a = source_a.join("IMG_0001.JPG");
    let b = source_b.join("IMG_0001.JPG");
    let dates = ["2026-01-07T11:33:05", "2026-01-08T12:34:06"];
    let dimensions = [(320, 240), (448, 288)];
    write_copy_pair_jpeg(&a, dimensions[0], 31, dates[0]);
    write_copy_pair_jpeg(&b, dimensions[1], 193, dates[1]);
    let sizes = [std::fs::metadata(&a).unwrap().len(), std::fs::metadata(&b).unwrap().len()];
    assert!(sizes.iter().all(|&n| n > 0) && sizes.iter().sum::<u64>() < 1_000_000);
    assert_ne!(sizes[0], sizes[1], "the independent authored files have different lengths");
    assert!(copy_pair_inventory(&dest).is_empty() && copy_pair_inventory(&holding).is_empty());
    CataloguedDestinationFixture { lib, source_a, source_b, dest, holding, a, b, dates, dimensions, sizes, make_missing }
}

fn assert_catalogued_destination_old(s: &Session, f: &CataloguedDestinationFixture, old: &CataloguedDestinationOld) {
    use lightcraft_catalog::{CaptureProvenance, Flag, MediaKind};
    let p = s.catalog.photo(old.id).unwrap();
    let green = s.catalog.label_from_name("Green");
    assert!(green.is_some());
    assert_eq!(p.kind, MediaKind::Image);
    assert_eq!(p.format, "JPEG");
    assert_eq!(p.captured.as_deref(), Some(f.dates[0]));
    assert_eq!(p.capture_provenance, CaptureProvenance::RecordedMetadata);
    assert_eq!(p.meta.camera, "Teststrip authored Ingest pair probe");
    assert_eq!((p.width as usize, p.height as usize), f.dimensions[0]);
    assert_eq!(p.file_size, f.sizes[0]);
    assert_eq!((p.flag, p.rating, p.label, p.deleted, p.copy_of), (Flag::Pick, 5, green, false, None));
    assert_eq!(Path::new(p.library_file().unwrap()), old.path);
}

fn catalogued_destination_first_copy(f: &CataloguedDestinationFixture) -> CataloguedDestinationOld {
    use lightcraft_catalog::PhotoId;
    let mut s = copy_pair_session(&f.lib);
    s.execute("library.pairs", &json!({"on":false})).unwrap();
    let r = copy_pair_import(&mut s, std::slice::from_ref(&f.a), &f.dest);
    assert_eq!(len(&r, "imported"), 1, "{r}");
    assert_eq!(len(&r, "duplicates"), 0, "{r}");
    assert_eq!(len(&r, "failed"), 0, "{r}");
    let old_id = PhotoId(r["imported"][0].as_u64().unwrap());
    let p = s.catalog.photo(old_id).unwrap();
    assert_eq!(s.catalog.len(), 1);
    let old_path = PathBuf::from(p.library_file().unwrap());
    assert_eq!(old_path, f.dest.join("IMG_0001.JPG"));
    let held = f.holding.join("A-held-original.JPG");
    let old = CataloguedDestinationOld { id: old_id, path: old_path, held };
    s.execute("photo.flag", &json!({"id":old_id.0,"flag":"pick"})).unwrap();
    s.execute("photo.rate", &json!({"id":old_id.0,"rating":5})).unwrap();
    s.execute("photo.label", &json!({"ids":[old_id.0],"label":"green"})).unwrap();
    assert_catalogued_destination_old(&s, f, &old);
    assert_eq!(copy_pair_inventory(&f.dest), [(String::from("IMG_0001.JPG"), f.sizes[0])]);
    s.close_library().unwrap();
    drop(s);
    old
}

fn catalogued_destination_prepare(f: &CataloguedDestinationFixture, old: &CataloguedDestinationOld) -> CataloguedDestinationBefore {
    // Only the disposable Copy output is moved, and only after its owner
    // closed. Both source files and the held A remain intact.
    if f.make_missing {
        assert!(!old.held.exists());
        std::fs::rename(&old.path, &old.held).unwrap();
        assert!(!old.path.exists());
        assert_eq!(std::fs::metadata(&old.held).unwrap().len(), f.sizes[0]);
    }
    CataloguedDestinationBefore { dest: copy_pair_inventory(&f.dest), holding: copy_pair_inventory(&f.holding) }
}

fn catalogued_destination_new_record(
    s: &Session,
    f: &CataloguedDestinationFixture,
    new_id: Option<lightcraft_catalog::PhotoId>,
) -> Option<CopyPairRecord> {
    use lightcraft_catalog::{CaptureProvenance, Flag, MediaKind};
    new_id.map(|id| {
        let p = s.catalog.photo(id).unwrap();
        assert_eq!(p.kind, MediaKind::Image);
        assert_eq!(p.format, "JPEG");
        assert_eq!(p.captured.as_deref(), Some(f.dates[1]));
        assert_eq!(p.capture_provenance, CaptureProvenance::RecordedMetadata);
        assert_eq!(p.meta.camera, "Teststrip authored Ingest pair probe");
        assert_eq!((p.width as usize, p.height as usize), f.dimensions[1]);
        assert_eq!(p.file_size, f.sizes[1]);
        assert_eq!((p.flag, p.rating, p.label, p.deleted, p.copy_of), (Flag::None, 0, None, false, None));
        let path = PathBuf::from(p.library_file().unwrap());
        assert_eq!(path.parent(), Some(f.dest.as_path()));
        assert_eq!(std::fs::symlink_metadata(&path).unwrap().len(), f.sizes[1]);
        CopyPairRecord { id, path }
    })
}

fn assert_catalogued_destination_files(f: &CataloguedDestinationFixture, before: &CataloguedDestinationBefore, final_dest: &[(String, u64)]) {
    assert_eq!(copy_pair_inventory(&f.source_a), [(String::from("IMG_0001.JPG"), f.sizes[0])]);
    assert_eq!(copy_pair_inventory(&f.source_b), [(String::from("IMG_0001.JPG"), f.sizes[1])]);
    assert_eq!(copy_pair_inventory(&f.holding), before.holding);
    assert_eq!(copy_pair_inventory(&f.dest).as_slice(), final_dest);
}

fn catalogued_destination_reopen_and_copy(f: &CataloguedDestinationFixture, old: &CataloguedDestinationOld) -> Session {
    let mut s = copy_pair_session(&f.lib);
    assert_catalogued_destination_old(&s, f, old);
    let missing = s.execute("library.source", &json!({"kind":"missing","wait":true})).unwrap();
    assert_eq!(missing["count"], if f.make_missing { 1 } else { 0 });
    assert_eq!(s.visible_cloned(), if f.make_missing { vec![old.id] } else { vec![] });
    s.execute("library.source", &json!({"kind":"all","wait":true})).unwrap();
    s
}

fn catalogued_destination_second_copy(
    f: &CataloguedDestinationFixture,
    old: &CataloguedDestinationOld,
    before: &CataloguedDestinationBefore,
) -> CataloguedDestinationWarm {
    use lightcraft_catalog::PhotoId;
    let mut s = catalogued_destination_reopen_and_copy(f, old);
    let r = copy_pair_import(&mut s, std::slice::from_ref(&f.b), &f.dest);
    let imported = r["imported"].as_array().unwrap();
    assert!(imported.len() <= 1, "{r}");
    let new_id = imported.first().map(|id| PhotoId(id.as_u64().unwrap()));
    assert!(new_id != Some(old.id), "an unrelated source must not claim the old record: {r}");
    assert_catalogued_destination_old(&s, f, old);
    let record = catalogued_destination_new_record(&s, f, new_id);
    let account = s.execute("library.account", &json!({})).unwrap();
    assert_eq!(s.catalog.len(), if new_id.is_some() { 2 } else { 1 });
    assert_eq!(account["photos"].as_u64(), Some(s.catalog.len() as u64));
    assert_eq!(account["companionsFolded"], 0);
    let final_dest = copy_pair_inventory(&f.dest);
    assert_catalogued_destination_files(f, before, &final_dest);
    s.close_library().unwrap();
    drop(s);
    CataloguedDestinationWarm { receipt: r, new_id, record, account, final_dest }
}

fn assert_catalogued_destination_receipt(
    f: &CataloguedDestinationFixture,
    old: &CataloguedDestinationOld,
    before: &CataloguedDestinationBefore,
    warm: &CataloguedDestinationWarm,
    cold_account: &Value,
) {
    let r = &warm.receipt;
    // Desired authority only after both independent records and cold state
    // have been captured. The old failure has two IDs for one original path.
    if let Some(record) = &warm.record {
        assert_eq!(len(r, "failed"), 0, "{r}");
        assert_eq!(len(r, "duplicates"), 0, "{r}");
        assert_ne!(record.path, old.path, "a foreign Copy published into the old catalogued pathname; {cold_account}");
        let mut expected = before.dest.clone();
        expected.push((record.path.file_name().unwrap().to_str().unwrap().into(), f.sizes[1]));
        expected.sort();
        assert_eq!(warm.final_dest, expected);
        assert_eq!(cold_account["originalFiles"], 2);
    } else {
        assert!(f.make_missing, "the ordinary present-file suffix control must import the second source: {r}");
        assert_eq!(len(r, "duplicates"), 0, "{r}");
        assert_eq!(len(r, "failed"), 1, "a blocked foreign Copy needs an explicit receipt: {r}");
        assert_eq!(r["failed"][0][0], f.b.to_str().unwrap());
        assert!(r["failed"][0][1].as_str().is_some_and(|reason| !reason.trim().is_empty()), "{r}");
        assert_eq!(warm.final_dest, before.dest, "a refusal may not leave a publication behind");
        assert_eq!(cold_account["originalFiles"], 1);
    }
}

fn assert_catalogued_destination_missing(
    f: &CataloguedDestinationFixture,
    old: &CataloguedDestinationOld,
    old_path_bytes: Option<u64>,
    cold_missing: &Value,
    cold_missing_ids: &[lightcraft_catalog::PhotoId],
) {
    if f.make_missing {
        assert_eq!(old_path_bytes, None, "the missing original's path must remain absent");
        assert_eq!(cold_missing["count"], 1);
        assert_eq!(cold_missing_ids, [old.id]);
    } else {
        assert_eq!(old_path_bytes, Some(f.sizes[0]));
        assert_eq!(cold_missing["count"], 0);
        assert!(cold_missing_ids.is_empty());
    }
}

fn catalogued_destination_assert_cold(
    f: &CataloguedDestinationFixture,
    old: &CataloguedDestinationOld,
    before: &CataloguedDestinationBefore,
    warm: &CataloguedDestinationWarm,
) {
    let mut cold = copy_pair_session(&f.lib);
    assert_catalogued_destination_old(&cold, f, old);
    assert_eq!(catalogued_destination_new_record(&cold, f, warm.new_id), warm.record);
    assert_eq!(cold.catalog.len(), if warm.new_id.is_some() { 2 } else { 1 });
    let cold_account = cold.execute("library.account", &json!({})).unwrap();
    for key in ["photos", "originalFiles", "companionsFolded", "picked", "rejected", "undecided"] {
        assert_eq!(warm.account[key], cold_account[key], "{key}");
    }
    let cold_missing = cold.execute("library.source", &json!({"kind":"missing","wait":true})).unwrap();
    let cold_missing_ids = cold.visible_cloned();
    assert_catalogued_destination_files(f, before, &warm.final_dest);
    let old_path_bytes = std::fs::metadata(&old.path).ok().map(|m| m.len());
    let make_missing = f.make_missing;
    let old_id = old.id;
    let old_path = &old.path;
    let warm_record = &warm.record;
    let r = &warm.receipt;
    let final_dest = &warm.final_dest;
    eprintln!(
        "missing before={make_missing}, old={old_id:?} {old_path:?}, new={warm_record:?}, receipt={r}, cold account={cold_account}, cold missing={cold_missing} {cold_missing_ids:?}, old disk bytes={old_path_bytes:?}, dest={final_dest:?}"
    );
    assert_catalogued_destination_receipt(f, old, before, warm, &cold_account);
    assert_catalogued_destination_missing(f, old, old_path_bytes, &cold_missing, &cold_missing_ids);
    cold.close_library().unwrap();
}

/// Copy must not publish a different capture into a missing pathname still
/// owned by an existing library record. The original remains in a safe
/// sibling directory in the missing lane; its independent mark is never
/// used as authority for the second Copy.
fn exercise_copy_into_catalogued_destination(make_missing: bool) {
    let f = catalogued_destination_fixture(make_missing);
    let old = catalogued_destination_first_copy(&f);
    let before = catalogued_destination_prepare(&f, &old);
    let warm = catalogued_destination_second_copy(&f, &old, &before);
    catalogued_destination_assert_cold(&f, &old, &before, &warm);
}

#[test]
fn copy_does_not_publish_foreign_capture_at_missing_catalogued_original_path() {
    exercise_copy_into_catalogued_destination(false);
    exercise_copy_into_catalogued_destination(true);
}

/// Change only a synthetic snapshot's physical source pointer; the native
/// loader must be able to hold the resulting legacy alias without silently
/// selecting either independent master as the rightful physical owner.
fn alias_fixture_source_path(value: &mut Value, from: &str, to: &str) -> usize {
    if let Some(source) = value.get_mut("source")
        && source.get("type").and_then(Value::as_str) == Some("file")
        && source.get("path").and_then(Value::as_str) == Some(from)
    {
        source["path"] = json!(to);
        return 1;
    }
    match value {
        Value::Object(map) => map.values_mut().map(|v| alias_fixture_source_path(v, from, to)).sum(),
        Value::Array(items) => items.iter_mut().map(|v| alias_fixture_source_path(v, from, to)).sum(),
        _ => 0,
    }
}

/// Existing libraries can already contain two distinct masters claiming
/// the same file. Even a fixed Copy allocator cannot repair those records.
#[test]
fn original_and_native_export_refuse_ambiguous_legacy_physical_path_owners() {
    use lightcraft_catalog::{Flag, PhotoId};
    let base = std::fs::canonicalize(temp_dir("export-legacy-ambiguous-path-owners")).unwrap();
    let source_a = base.join("source-A");
    let source_b = base.join("source-B");
    let holding = base.join("holding");
    let clean_out = base.join("clean-output");
    let missing_out = base.join("missing-output");
    let alias_out = base.join("alias-output");
    let clean_lib = base.join("clean-library");
    let legacy_lib = base.join("legacy-library");
    for dir in [&source_a, &source_b, &holding, &clean_out, &missing_out, &alias_out, &legacy_lib] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let a = source_a.join("IMG_0001.JPG");
    let b = source_b.join("IMG_0001.JPG");
    write_copy_pair_jpeg(&a, (320, 240), 35, "2026-01-07T11:33:05");
    write_copy_pair_jpeg(&b, (448, 288), 199, "2026-01-08T12:34:06");
    let a_size = std::fs::metadata(&a).unwrap().len();
    let b_size = std::fs::metadata(&b).unwrap().len();
    assert!(a_size > 0 && b_size > 0 && a_size + b_size < 1_000_000 && a_size != b_size);
    let mut s = copy_pair_session(&clean_lib);
    let add = |s: &mut Session, path: &Path| {
        let r = s.execute("library.import", &json!({"paths":[path],"mode":"add"})).unwrap();
        assert_eq!(len(&r, "imported"), 1, "{r}");
        assert_eq!(len(&r, "duplicates"), 0, "{r}");
        assert_eq!(len(&r, "failed"), 0, "{r}");
        PhotoId(r["imported"][0].as_u64().unwrap())
    };
    let a_id = add(&mut s, &a);
    let b_id = add(&mut s, &b);
    assert_ne!(a_id, b_id);
    s.execute("photo.flag", &json!({"id":a_id.0,"flag":"pick"})).unwrap();
    s.execute("photo.rate", &json!({"id":a_id.0,"rating":5})).unwrap();
    s.execute("photo.label", &json!({"ids":[a_id.0],"label":"green"})).unwrap();
    let copy = s.execute("photo.virtualCopy", &json!({"ids":[b_id.0],"name":"B view"})).unwrap();
    assert_eq!(len(&copy, "ids"), 1, "{copy}");
    let virtual_id = PhotoId(copy["ids"][0].as_u64().unwrap());
    assert!(virtual_id != a_id && virtual_id != b_id);
    assert_eq!(s.catalog.photo(virtual_id).unwrap().copy_of, Some(b_id));
    let expected_marks = [a_id, b_id, virtual_id].map(|id| {
        let p = s.catalog.photo(id).unwrap();
        (p.flag, p.rating, p.label, p.deleted)
    });
    let green = s.catalog.label_from_name("Green");
    assert!(green.is_some());
    assert_eq!(expected_marks[0], (Flag::Pick, 5, green, false));
    let assert_marks = |s: &Session| {
        assert_eq!(
            [a_id, b_id, virtual_id].map(|id| {
                let p = s.catalog.photo(id).unwrap();
                (p.flag, p.rating, p.label, p.deleted)
            }),
            expected_marks
        );
        assert_eq!(s.catalog.photo(a_id).unwrap().file_size, a_size);
        assert_eq!(s.catalog.photo(b_id).unwrap().file_size, b_size);
        assert!(s.catalog.photo(a_id).unwrap().copy_of.is_none() && s.catalog.photo(b_id).unwrap().copy_of.is_none());
        assert_eq!(s.catalog.photo(virtual_id).unwrap().copy_of, Some(b_id));
    };
    // The native control's app.export command calls these engine entry
    // points; Session::execute only dispatches engine commands.
    let export = |s: &mut Session, id: PhotoId, path: &Path, format: &str| -> Result<Value, String> {
        use crate::export::{Destination, Disk, ExportFormat, ExportOptions, prepare_batch, run_batch, write_file};
        assert!(!path.exists());
        s.execute("library.select", &json!({"ids":[id.0],"active":id.0})).unwrap();
        let p = s.export_params_or(&json!({"id":id.0,"format":format,"path":path,"longEdge":0}), ExportFormat::Png)?;
        let opts = ExportOptions::from_params_or(&p, ExportFormat::Png).map_err(|e| e.to_string())?;
        let items = prepare_batch(s, &[id], &opts)?;
        let files = run_batch(
            items,
            &opts,
            &Destination { dir: String::new(), exact: Some(path.to_str().unwrap().into()) },
            &mut write_file,
            Disk::native(),
            true,
            &mut |_, _| true,
        )?;
        assert_eq!(files.len(), 1);
        let file = files.into_iter().next().unwrap();
        assert!(file.get("error").is_none(), "single-item stop-on-error route should return Err: {file}");
        Ok(file)
    };
    // Separate physical masters and a same-master virtual record are normal.
    let clean_original = clean_out.join("B-original.JPG");
    let clean_render = clean_out.join("B-native.png");
    let clean_virtual = clean_out.join("B-virtual.png");
    for (id, path, format) in [(b_id, &clean_original, "original"), (b_id, &clean_render, "png"), (virtual_id, &clean_virtual, "png")] {
        let result = export(&mut s, id, path, format).unwrap();
        assert!(path.is_file() && std::fs::metadata(path).unwrap().len() > 0, "{result}");
        assert_eq!((result["width"].as_u64(), result["height"].as_u64()), (Some(448), Some(288)), "{result}");
    }
    assert_marks(&s);
    let mut catalog_snapshot: Value = serde_json::from_str(&s.catalog.to_snapshot()).unwrap();
    s.close_library().unwrap();
    drop(s);
    let held = holding.join("A-held-original.JPG");
    assert!(!held.exists());
    std::fs::rename(&a, &held).unwrap();
    assert!(!a.exists() && held.is_file());
    // No smart previews were built. Without a current original, neither
    // Original nor the native rendered export can quietly return another file.
    let mut s = copy_pair_session(&clean_lib);
    let missing = s.execute("library.source", &json!({"kind":"missing","wait":true})).unwrap();
    assert_eq!(missing["count"], 1);
    assert_eq!(s.visible_cloned(), vec![a_id]);
    s.execute("library.source", &json!({"kind":"all","wait":true})).unwrap();
    let missing_original = export(&mut s, a_id, &missing_out.join("A-original.JPG"), "original");
    let missing_render = export(&mut s, a_id, &missing_out.join("A-native.png"), "png");
    assert_marks(&s);
    s.close_library().unwrap();
    drop(s);

    // Seed the old alias through snapshot JSON, NOT a future Add/Relink API
    // that may correctly reject duplicate ownership. Both authored masters
    // retain their own metadata and marks. The real native library opener
    // and export command operate on this disposable historical state.
    assert_eq!(alias_fixture_source_path(&mut catalog_snapshot, a.to_str().unwrap(), b.to_str().unwrap()), 1);
    let snapshot = json!({"format":"lightcraft-catalog","version":lightcraft_catalog::journal::VERSION,"seq":0,"catalog":catalog_snapshot});
    std::fs::write(legacy_lib.join("catalog.snap"), serde_json::to_vec(&snapshot).unwrap()).unwrap();
    let mut legacy = copy_pair_session(&legacy_lib);
    assert_eq!(legacy.catalog.len(), 3);
    assert_marks(&legacy);
    for id in [a_id, b_id, virtual_id] {
        assert_eq!(Path::new(legacy.catalog.photo(id).unwrap().library_file().unwrap()), b.as_path());
    }
    let account = legacy.execute("library.account", &json!({})).unwrap();
    assert_eq!(account["originalFiles"], 1);
    let a_original = export(&mut legacy, a_id, &alias_out.join("A-original.JPG"), "original");
    let a_render = export(&mut legacy, a_id, &alias_out.join("A-native.png"), "png");
    let b_original = export(&mut legacy, b_id, &alias_out.join("B-original.JPG"), "original");
    let b_render = export(&mut legacy, b_id, &alias_out.join("B-native.png"), "png");
    let virtual_render = export(&mut legacy, virtual_id, &alias_out.join("B-virtual.png"), "png");
    assert_marks(&legacy);
    let alias_inventory = copy_pair_inventory(&alias_out);
    let missing_inventory = copy_pair_inventory(&missing_out);
    assert!(!a.exists());
    assert_eq!(copy_pair_inventory(&holding), [(String::from("A-held-original.JPG"), a_size)]);
    assert_eq!(copy_pair_inventory(&source_b), [(String::from("IMG_0001.JPG"), b_size)]);
    legacy.close_library().unwrap();
    // Desired guards after collecting all old native results and inventories.
    assert!(
        missing_original.is_err() && missing_render.is_err() && missing_inventory.is_empty(),
        "missing physical source must refuse native export: Original={missing_original:?}, rendered={missing_render:?}, files={missing_inventory:?}"
    );
    assert!(
        a_original.is_err() && a_render.is_err() && b_original.is_err() && b_render.is_err() && virtual_render.is_err(),
        "ambiguous independent owners cannot authorize source bytes: A Original={a_original:?}, A native={a_render:?}, B Original={b_original:?}, B native={b_render:?}, virtual B={virtual_render:?}, files={alias_inventory:?}"
    );
    assert!(alias_inventory.is_empty(), "no output or sidecar may escape refusal: {alias_inventory:?}");
}

/// This is a real owner + worker preparation, not a fabricated lease or
/// direct destination allocation. The unavailable A path remains reserved.
#[test]
fn copy_publication_lease_blocks_paths_before_and_after_prepare_but_allows_marks() {
    use crate::import::{ImportJob, ImportMode, ImportOptions, Organize};
    use lightcraft_catalog::{Flag, Op, Photo, PhotoId, Source};
    let base = std::fs::canonicalize(temp_dir("copy-owner-path-lease")).unwrap();
    let dest = base.join("destination");
    let source = base.join("source");
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::create_dir_all(&source).unwrap();
    let old = dest.join("IMG_0001.JPG");
    let incoming = source.join("IMG_0001.JPG");
    let held = base.join("held-old.JPG");
    write_copy_pair_jpeg(&old, (120, 80), 12, "2026-01-01T11:00:00");
    write_copy_pair_jpeg(&incoming, (96, 64), 91, "2026-01-02T11:00:00");
    let mut s = copy_pair_session(&base.join("library"));
    let added = s.execute("library.import", &json!({"paths":[&old],"mode":"add"})).unwrap();
    assert_eq!(len(&added, "imported"), 1);
    let id = PhotoId(added["imported"][0].as_u64().unwrap());
    std::fs::rename(&old, &held).unwrap();
    assert!(!old.exists() && held.is_file());
    let opts =
        ImportOptions { mode: ImportMode::Copy, destination: Some(dest.to_str().unwrap().into()), organize: Organize::Flat, ..Default::default() };
    let mut job = ImportJob::new(&mut s, opts.clone()).unwrap();
    assert!(s.import_path_busy());
    let refused = |s: &mut Session| {
        let other = Photo::new(PhotoId(999_999), Source::File { path: old.to_str().unwrap().into() }, "IMG_0001.JPG", "JPEG", 96, 64, CLOCK);
        let err = s.commit("unleased path claim", Op::AddPhoto { photo: Box::new(other) }).unwrap_err().to_string();
        assert!(err.contains("copied or moved"), "{err}");
        let err = s.execute("photo.relink", &json!({"id":id.0,"path":&incoming})).unwrap_err().to_string();
        assert!(err.contains("copied or moved"), "{err}");
        assert!(ImportJob::new(s, ImportOptions { mode: ImportMode::Add, ..Default::default() }).is_err());
        assert!(s.begin_output_publication().is_err());
        assert!(s.close_library().is_err());
        assert_eq!(s.catalog.len(), 1);
        assert_eq!(Path::new(s.catalog.photo(id).unwrap().library_file().unwrap()), old);
    };
    refused(&mut s);
    let prepared = job.prepare(&[incoming.to_str().unwrap().into()], &std::sync::atomic::AtomicBool::new(false));
    let now = job.now().to_string();
    let copy = dest.join("IMG_0001-1.JPG");
    assert!(!old.exists() && copy.is_file() && incoming.is_file() && held.is_file());
    drop(job);
    assert!(s.import_path_busy(), "the queued Prepared still owns the path namespace");
    refused(&mut s);
    s.execute("photo.flag", &json!({"id":id.0,"flag":"pick"})).unwrap();
    s.execute("photo.rate", &json!({"id":id.0,"rating":5})).unwrap();
    s.execute("photo.label", &json!({"ids":[id.0],"label":"green"})).unwrap();
    let mut personal = lightcraft_develop::DevelopSettings::default();
    personal.light.exposure = 0.75;
    s.set_develop(id, personal, "Personal").unwrap();
    let report = crate::import::commit_prepared(&mut s, &opts, &now, prepared).unwrap();
    assert_eq!(report.imported.len(), 1, "{report:?}");
    assert!(report.failed.is_empty() && report.duplicates.is_empty());
    let new = PhotoId(report.imported[0]);
    assert_ne!(new, id);
    assert!(!s.import_path_busy(), "last owned Prepared was consumed");
    let old_row = s.catalog.photo(id).unwrap();
    let green = s.catalog.label_from_name("Green");
    assert!(green.is_some());
    assert_eq!((old_row.flag, old_row.rating, old_row.label), (Flag::Pick, 5, green));
    assert_eq!(old_row.develop.light.exposure, 0.75);
    assert_eq!(Path::new(old_row.library_file().unwrap()), old);
    assert_eq!(Path::new(s.catalog.photo(new).unwrap().library_file().unwrap()), copy);
    assert!(!old.exists() && copy.is_file() && incoming.is_file() && held.is_file());
    let output = s.begin_output_publication().unwrap();
    assert!(ImportJob::new(&mut s, opts).is_err(), "inverse output exclusion");
    drop(output);
    s.close_library().unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn cancelled_move_prepared_retains_source_and_releases_only_on_last_drop() {
    use crate::import::{ImportJob, ImportMode, ImportOptions, Organize};
    let base = std::fs::canonicalize(temp_dir("move-owner-path-cancel")).unwrap();
    let dest = base.join("destination");
    let source = base.join("source.png");
    write_png(&source, 37);
    let mut s = copy_pair_session(&base.join("library"));
    let opts =
        ImportOptions { mode: ImportMode::Move, destination: Some(dest.to_str().unwrap().into()), organize: Organize::Flat, ..Default::default() };
    let mut job = ImportJob::new(&mut s, opts.clone()).unwrap();
    let placed = dest.join("source.png");
    let prepared = job.prepare(&[source.to_str().unwrap().into()], &std::sync::atomic::AtomicBool::new(false));
    assert!(source.is_file() && placed.is_file());
    drop(job);
    assert!(s.import_path_busy());
    prepared.rollback();
    assert!(source.is_file() && !placed.exists());
    assert!(s.import_path_busy(), "rollback alone does not discard the queued receipt");
    assert!(s.begin_output_publication().is_err());
    drop(prepared);
    assert!(!s.import_path_busy() && s.catalog.is_empty());
    let next = ImportJob::new(&mut s, opts).unwrap();
    assert!(s.import_path_busy());
    drop(next);
    assert!(!s.import_path_busy());
    s.close_library().unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn active_output_tokens_fence_new_path_claims_until_both_are_dropped() {
    use crate::import::{ImportJob, ImportMode, ImportOptions, Organize};
    use lightcraft_catalog::{Op, Photo, PhotoId, Source};
    let base = std::fs::canonicalize(temp_dir("output-owner-path-lease")).unwrap();
    let mut s = copy_pair_session(&base.join("library"));
    let opts = ImportOptions {
        mode: ImportMode::Copy,
        destination: Some(base.join("dest").to_str().unwrap().into()),
        organize: Organize::Flat,
        ..Default::default()
    };
    let first = s.begin_output_publication().unwrap();
    let second = s.begin_output_publication().unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &second));
    let assert_refusal = |s: &mut Session| {
        assert!(ImportJob::new(s, opts.clone()).is_err());
        let path = base.join("future.jpg");
        let p = Photo::new(PhotoId(999_998), Source::File { path: path.to_str().unwrap().into() }, "future.jpg", "JPEG", 96, 64, CLOCK);
        let err = s.commit("unleased Add", Op::AddPhoto { photo: Box::new(p) }).unwrap_err().to_string();
        assert!(err.contains("output files are being written"), "{err}");
        assert!(s.close_library().is_err());
        assert!(s.catalog.is_empty() && !path.exists());
    };
    assert_refusal(&mut s);
    drop(first);
    assert_refusal(&mut s);
    drop(second);
    let job = ImportJob::new(&mut s, opts).unwrap();
    assert!(s.begin_output_publication().is_err());
    drop(job);
    assert!(!s.import_path_busy());
    s.close_library().unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

/// Intentionally bypass the supported owner fence to seed an impossible live
/// conflict. The commit cannot infer deletion authority from this old record.
#[test]
fn detected_late_path_claim_retains_every_published_output_and_source() {
    use crate::import::{ImportJob, ImportMode, ImportOptions, Organize};
    use lightcraft_catalog::{Flag, Op, Photo, PhotoId, Source};
    for mode in [ImportMode::Copy, ImportMode::Move] {
        let base = std::fs::canonicalize(temp_dir(if mode == ImportMode::Copy { "copy-late-claim" } else { "move-late-claim" })).unwrap();
        let dest = base.join("destination");
        let source = base.join("source.png");
        let claimed = dest.join("source.png");
        write_png(&source, 33);
        let mut s = copy_pair_session(&base.join("library"));
        let opts = ImportOptions { mode, destination: Some(dest.to_str().unwrap().into()), organize: Organize::Flat, ..Default::default() };
        let mut job = ImportJob::new(&mut s, opts.clone()).unwrap();
        let prepared = job.prepare(&[source.to_str().unwrap().into()], &std::sync::atomic::AtomicBool::new(false));
        let now = job.now().to_string();
        assert!(source.is_file() && claimed.is_file());
        drop(job);
        let id = PhotoId(99);
        let mut ph = Photo::new(id, Source::File { path: claimed.to_str().unwrap().into() }, "source.png", "PNG", 40, 24, CLOCK);
        ph.flag = Flag::Pick;
        ph.rating = 4;
        // Deliberate fixture-only direct catalog mutation: real Session path
        // APIs must refuse this before publication/association.
        s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();
        let err = crate::import::commit_prepared(&mut s, &opts, &now, prepared).unwrap_err().to_string();
        assert!(err.contains("reserved by another catalog record") && err.contains("published outputs were kept"), "{err}");
        assert!(source.is_file() && claimed.is_file(), "a late conflict grants no removal or Move authority");
        assert_eq!(s.catalog.len(), 1);
        let old = s.catalog.photo(id).unwrap();
        assert_eq!((old.flag, old.rating), (Flag::Pick, 4));
        assert_eq!(Path::new(old.library_file().unwrap()), claimed);
        assert!(!s.import_path_busy());
        s.close_library().unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[test]
fn queued_ingest_ledger_prevents_transfer_or_output_admission_without_consuming_queue() {
    use crate::import::{ImportJob, ImportMode, ImportOptions, Organize};
    let base = std::fs::canonicalize(temp_dir("path-lease-ingest-queue")).unwrap();
    let source = base.join("source.png");
    write_png(&source, 19);
    let mut s = copy_pair_session(&base.join("library"));
    let request = crate::ingest::Request { paths: vec![source.to_str().unwrap().into()], ..Default::default() };
    let first = crate::ingest::start(&mut s, request.clone()).unwrap();
    let queued = crate::ingest::start(&mut s, request).unwrap();
    assert_ne!(first, queued);
    let before = crate::ingest::state(&mut s);
    assert_eq!(before["next"], json!([queued]));
    let opts = ImportOptions {
        mode: ImportMode::Copy,
        destination: Some(base.join("dest").to_str().unwrap().into()),
        organize: Organize::Flat,
        ..Default::default()
    };
    assert!(ImportJob::new(&mut s, opts.clone()).is_err());
    assert!(s.begin_output_publication().is_err());
    let after = crate::ingest::state(&mut s);
    assert_eq!(after["next"], before["next"]);
    assert_eq!(crate::ingest::cancel(&mut s), Some(first));
    assert_eq!(crate::ingest::cancel(&mut s), Some(queued));
    let job = ImportJob::new(&mut s, opts).unwrap();
    assert!(s.import_path_busy());
    let request = crate::ingest::Request { paths: vec![source.to_str().unwrap().into()], ..Default::default() };
    assert!(crate::ingest::start(&mut s, request).is_err());
    assert!(!crate::ingest::pump(&mut s, None));
    assert_eq!(crate::ingest::state(&mut s)["next"], json!([]));
    drop(job);
    assert!(!s.import_path_busy());
    s.close_library().unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

/// The detached writer's owner token must keep the native lock even after
/// its Session is dropped. Queued preparations never take such a token.
#[test]
fn detached_output_retains_native_library_lock_until_last_token_drops() {
    let base = std::fs::canonicalize(temp_dir("detached-output-native-lock")).unwrap();
    let lib = base.join("library");
    let s = copy_pair_session(&lib);
    let first = s.begin_output_publication().unwrap();
    let second = s.begin_output_publication().unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &second));
    drop(s);
    let mut successor = Session::new().with_fs();
    assert!(successor.open_library(&lib, false).is_err(), "detached output still owns the library lock");
    assert!(matches!(lightcraft_catalog::LibraryLock::acquire(&lib, "successor"), Err(lightcraft_catalog::lock::LockError::InUse(_))));
    drop(first);
    assert!(successor.open_library(&lib, false).is_err(), "one remaining token still owns the library lock");
    drop(second);
    successor.open_library(&lib, false).unwrap();
    successor.close_library().unwrap();
    successor.release_library_lock();
    drop(successor);
    let _ = std::fs::remove_dir_all(&base);
}

/// Copy verifies against the probe's content hash (issue #134): the hash, not a re-read of the
/// source, is the reference — a copy that matches the source but not the hash is refused, a
/// corrupted copy is caught, and the file hash agrees with `hash_bytes` across read chunks.
#[test]
fn copy_is_verified_against_the_probe_hash() {
    use crate::import_move::copy_verified;
    let base = temp_dir("copyhash");
    let src = base.join("src.bin");
    // larger than one 1 MB read, not a multiple of it
    let bytes: Vec<u8> = (0..(3 << 20) + 12_345u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    std::fs::write(&src, &bytes).unwrap();
    let good = lightcraft_preview::hash_bytes(&bytes);
    copy_verified(&src, &base.join("ok.bin"), Some(good)).unwrap();
    assert_eq!(std::fs::read(base.join("ok.bin")).unwrap(), bytes);
    // a hash that doesn't match: refused (a byte compare with the source would have passed)
    let stale = lightcraft_preview::hash_bytes(b"what the probe read earlier");
    let e = copy_verified(&src, &base.join("stale.bin"), Some(stale)).unwrap_err();
    assert!(e.to_string().contains("differs"), "{e}");
    assert!(!base.join("stale.bin").exists(), "the refused copy is removed");
    // a copy that comes out different: caught by the hash
    inject(Fault::Corrupt);
    let r = copy_verified(&src, &base.join("bad.bin"), Some(good));
    inject(Fault::None);
    assert!(r.is_err());
    assert!(!base.join("bad.bin").exists());
    assert_eq!(std::fs::read(&src).unwrap(), bytes, "the source is untouched");
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(windows)]
#[test]
fn copies_without_file_ids_check_the_path_and_clean_up_only_the_writer() {
    use crate::import_move::finish_unidentified_copy;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    let dir = temp_dir("unidentified-copy");
    let dst = dir.join("dest");
    let moved = dir.join("moved");
    let mut out = OpenOptions::new().read(true).write(true).create_new(true).open(&dst).unwrap();
    out.write_all(b"photo").unwrap();
    let out = finish_unidentified_copy(&dst, out, Ok(())).unwrap();
    assert_eq!(fs::read(&dst).unwrap(), b"photo");
    fs::rename(&dst, &moved).unwrap();
    fs::write(&dst, b"other").unwrap();
    assert!(finish_unidentified_copy(&dst, out, Ok(())).is_err());
    assert_eq!(fs::read(&dst).unwrap(), b"other");
    assert!(!moved.exists());
    fs::remove_dir_all(dir).unwrap();
}

/// A file replaced after Review Import probed it is not imported on the strength of the old probe:
/// its copy no longer matches the probe's hash, so it's reported as failed and nothing is left.
#[test]
fn copy_import_refuses_a_file_changed_since_the_review() {
    let base = temp_dir("copychanged");
    let (card, dest) = (base.join("card"), base.join("out"));
    write_png(&card.join("a.png"), 3);
    let mut s = session();
    let r = s.execute("library.importPreview", &json!({"paths": [card.to_string_lossy()]})).unwrap();
    assert_eq!(r["scanned"], 1, "{r}");
    write_png(&card.join("a.png"), 9); // other pixels
    let r = s
        .execute(
            "library.import",
            &json!({"paths": [card.to_string_lossy()], "mode": "copy", "destination": dest.to_string_lossy(), "organize": "flat"}),
        )
        .unwrap();
    assert_eq!(len(&r, "imported"), 0, "{r}");
    assert_eq!(len(&r, "failed"), 1, "{r}");
    assert!(r.to_string().contains("changed meanwhile"), "{r}");
    assert_eq!(files_under(&dest), Vec::<String>::new());
    // importing again probes afresh and succeeds
    let r = s
        .execute(
            "library.import",
            &json!({"paths": [card.to_string_lossy()], "mode": "copy", "destination": dest.to_string_lossy(), "organize": "flat"}),
        )
        .unwrap();
    assert_eq!(len(&r, "imported"), 1, "{r}");
    let _ = std::fs::remove_dir_all(&base);
}

/// A source that can't be removed (a read-only card) stays and is reported; the photo is
/// imported from its copy.
#[test]
fn a_source_that_cannot_be_removed_is_kept_and_reported() {
    let base = temp_dir("ro");
    let (card, dest) = (base.join("card"), base.join("out"));
    write_png(&card.join("a.png"), 1);
    let mut s = session();
    inject(Fault::FailRemove);
    let r = import_move(&mut s, &[&card], &dest, json!({"organize": "flat"}));
    inject(Fault::None);
    assert_eq!(len(&r, "imported"), 1, "{r}");
    assert_eq!(len(&r, "moved"), 0, "{r}");
    assert_eq!(len(&r, "kept"), 1, "{r}");
    assert!(r["kept"][0]["reason"].as_str().unwrap().contains("could not remove"), "{r}");
    assert!(card.join("a.png").is_file() && dest.join("a.png").is_file());
    assert_eq!(photo_paths(&s), [dest.join("a.png").to_string_lossy()]);
    let _ = std::fs::remove_dir_all(&base);
}

/// Duplicates, unreadable files and files that fail (here: a different sidecar already at the
/// destination) keep their sources; the rest of the batch still moves.
#[test]
fn duplicates_and_failures_keep_their_sources() {
    let base = temp_dir("dup");
    let (lib_src, card, dest) = (base.join("old"), base.join("card"), base.join("out"));
    write_png(&lib_src.join("known.png"), 7);
    let mut s = session();
    s.execute("library.import", &json!({"paths": [lib_src.to_string_lossy()]})).unwrap();
    std::fs::create_dir_all(&card).unwrap();
    std::fs::copy(lib_src.join("known.png"), card.join("same.png")).unwrap(); // same bytes
    write_png(&card.join("a.png"), 1);
    std::fs::write(card.join("a.xmp"), xmp(1)).unwrap();
    write_png(&card.join("b.png"), 2);
    std::fs::write(card.join("broken.jpg"), "garbage").unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("a.xmp"), xmp(5)).unwrap(); // someone else's sidecar
    let r = import_move(&mut s, &[&card], &dest, json!({"organize": "flat"}));
    assert_eq!(len(&r, "duplicates"), 1, "{r}");
    assert_eq!(len(&r, "failed"), 2, "{r}"); // broken.jpg (unreadable) and a.png (sidecar clash)
    assert_eq!(len(&r, "moved"), 1, "{r}");
    assert_eq!(r["moved"][0]["from"], card.join("b.png").to_string_lossy().as_ref());
    assert_eq!(files_under(&card), ["a.png", "a.xmp", "broken.jpg", "same.png"]);
    assert_eq!(files_under(&dest), ["a.xmp", "b.png"], "a.png's copy was taken back");
    assert_eq!(std::fs::read_to_string(dest.join("a.xmp")).unwrap(), xmp(5), "never overwritten");
    let _ = std::fs::remove_dir_all(&base);
}

/// A taken name gets -1 (never overwritten), its sidecar follows the new name; a file already
/// inside the destination is added where it is, not moved.
#[test]
fn collisions_are_numbered_and_files_in_the_destination_stay() {
    let base = temp_dir("coll");
    let (card, dest) = (base.join("card"), base.join("out"));
    write_png(&card.join("a.png"), 1);
    std::fs::write(card.join("a.xmp"), xmp(2)).unwrap();
    write_png(&dest.join("a.png"), 9); // a different photo, same name
    let theirs = std::fs::read(dest.join("a.png")).unwrap();
    write_png(&dest.join("inbox/c.png"), 3);
    let mut s = session();
    let r = import_move(&mut s, &[&card, &dest.join("inbox")], &dest, json!({"organize": "flat"}));
    assert_eq!(len(&r, "imported"), 2, "{r}");
    assert_eq!(len(&r, "moved"), 1, "{r}");
    assert_eq!(len(&r, "kept"), 1, "{r}");
    assert_eq!(files_under(&dest), ["a-1.png", "a-1.xmp", "a.png", "inbox/c.png"]);
    assert_eq!(std::fs::read(dest.join("a.png")).unwrap(), theirs);
    assert!(photo_paths(&s).contains(&dest.join("inbox").join("c.png").to_string_lossy().to_string()));
    let _ = std::fs::remove_dir_all(&base);
}

/// A stem-named sidecar shared with a photo that isn't moved is copied along but stays beside
/// that photo.
#[test]
fn a_shared_sidecar_stays_with_the_photo_left_behind() {
    let base = temp_dir("shared");
    let (card, dest) = (base.join("card"), base.join("out"));
    write_png(&card.join("x.png"), 1);
    std::fs::write(card.join("x.tif"), "the other half (not imported)").unwrap();
    std::fs::write(card.join("x.xmp"), xmp(2)).unwrap();
    let mut s = session();
    let r = import_move(&mut s, &[&card.join("x.png")], &dest, json!({"organize": "flat"}));
    assert_eq!(len(&r, "moved"), 1, "{r}");
    assert_eq!(files_under(&dest), ["x.png", "x.xmp"]);
    assert_eq!(files_under(&card), ["x.tif", "x.xmp"]);
    assert!(r["kept"][0]["reason"].as_str().unwrap().contains("x.tif"), "{r}");
    let _ = std::fs::remove_dir_all(&base);
}

/// Issue #4713 for Import → Move: a JPEG and a PNG of one name, renamed apart by the move, don't
/// both take the shared stem sidecar. Only the file that owns it (the one that read it) gets it
/// under its new name; the other is not handed a copy of a packet that isn't its own.
#[test]
fn a_renamed_move_gives_the_stem_sidecar_only_to_its_owner() {
    let base = temp_dir("stem-owner");
    let (card, dest) = (base.join("card"), base.join("out"));
    write_png(&card.join("x.png"), 1);
    let img = lightcraft_raster::Rgba8 { width: 16, height: 16, data: vec![[90, 120, 150, 255]; 256] };
    let jpeg = lightcraft_codecs::encode_jpeg(
        &lightcraft_codecs::EncodeImage::rgba8(&img),
        90,
        lightcraft_codecs::ChromaSubsampling::S444,
        &lightcraft_codecs::EncodeMeta::default(),
    )
    .unwrap();
    std::fs::write(card.join("x.jpg"), jpeg).unwrap();
    std::fs::write(card.join("x.xmp"), xmp(2)).unwrap();
    let mut s = session();
    let r = import_move(&mut s, &[&card], &dest, json!({"organize": "flat", "rename": "{seq:4}"}));
    assert_eq!(len(&r, "moved"), 2, "{r}");
    let files = files_under(&dest);
    let sidecars: Vec<&String> = files.iter().filter(|f| f.ends_with(".xmp")).collect();
    assert_eq!(sidecars.len(), 1, "one photo owns x.xmp: {files:?}");
    let rated: Vec<String> = s.catalog.photos().filter(|p| p.rating == 2).map(|p| p.file_name.clone()).collect();
    assert_eq!(rated.len(), 1, "{rated:?}");
    let owner_stem = rated[0].rsplit_once('.').map_or(rated[0].as_str(), |(stem, _)| stem);
    assert_eq!(sidecars[0].as_str(), format!("{owner_stem}.xmp"), "the sidecar went with the photo that read it: {files:?}");
    let _ = std::fs::remove_dir_all(&base);
}

/// `x.jpg`, `x.png` and the `x.xmp` they share, on `card`.
fn write_pair(card: &Path) {
    write_png(&card.join("x.png"), 1);
    let img = lightcraft_raster::Rgba8 { width: 16, height: 16, data: vec![[90, 120, 150, 255]; 256] };
    let jpeg = lightcraft_codecs::encode_jpeg(
        &lightcraft_codecs::EncodeImage::rgba8(&img),
        90,
        lightcraft_codecs::ChromaSubsampling::S444,
        &lightcraft_codecs::EncodeMeta::default(),
    )
    .unwrap();
    std::fs::write(card.join("x.jpg"), jpeg).unwrap();
    std::fs::write(card.join("x.xmp"), xmp(2)).unwrap();
}

/// Both photos of a name are moved: the sidecar they share goes with them, and nothing is reported
/// as kept beside a photo that is gone.
#[test]
fn a_pair_moved_together_leaves_no_sidecar_behind() {
    let base = temp_dir("pair-moved");
    let (card, dest) = (base.join("card"), base.join("out"));
    write_pair(&card);
    let mut s = session();
    let r = import_move(&mut s, &[&card], &dest, json!({"organize": "flat", "rename": "{seq:4}"}));
    assert_eq!(len(&r, "moved"), 2, "{r}");
    assert_eq!(files_under(&card), Vec::<String>::new(), "{r}");
    assert_eq!(len(&r, "kept"), 0, "{r}");
    assert_eq!(files_under(&dest).iter().filter(|f| f.ends_with(".xmp")).count(), 1);
    let _ = std::fs::remove_dir_all(&base);
}

/// One photo of a pair can't be removed (its backup is gone by the end): the sidecar they share
/// stays beside it, whichever of the two it is.
#[test]
fn a_shared_sidecar_stays_when_one_of_the_pair_is_kept() {
    use crate::import::{ImportJob, ImportMode, ImportOptions, Organize, commit_prepared};
    for stays in ["x.jpg", "x.png"] {
        let base = temp_dir(&format!("pair-kept-{}", &stays[2..]));
        let (card, dest, backup) = (base.join("card"), base.join("out"), base.join("bk"));
        write_pair(&card);
        let packet = std::fs::read(card.join("x.xmp")).unwrap();
        let mut s = session();
        let opts = ImportOptions {
            mode: ImportMode::Move,
            destination: Some(dest.to_string_lossy().to_string()),
            backup: Some(backup.to_string_lossy().to_string()),
            organize: Organize::Flat,
            ..Default::default()
        };
        let mut job = ImportJob::new(&mut s, opts).unwrap();
        let prepared = job.prepare(&[card.to_string_lossy().to_string()], &std::sync::atomic::AtomicBool::new(false));
        std::fs::remove_file(backup.join(stays)).unwrap();
        let r = serde_json::to_value(commit_prepared(&mut s, &job.opts, job.now(), prepared).unwrap()).unwrap();
        assert_eq!(len(&r, "moved"), 1, "{stays}: {r}");
        assert_eq!(files_under(&card), [stays, "x.xmp"], "{stays}: {r}");
        assert_eq!(std::fs::read(card.join("x.xmp")).unwrap(), packet, "{stays}");
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// A sidecar whose copy at the destination is no longer the same stays at the source, though its
/// photo moved.
#[test]
fn a_sidecar_whose_copy_changed_stays_at_the_source() {
    use crate::import_move::{finish, finish_sidecars, place};
    let base = temp_dir("sidecar-recheck");
    let (card, dest) = (base.join("card"), base.join("dest"));
    std::fs::create_dir_all(&card).unwrap();
    std::fs::write(card.join("x.jpg"), b"photo bytes").unwrap();
    std::fs::write(card.join("x.xmp"), xmp(2)).unwrap();
    let placed = place(&card.join("x.jpg"), &dest, "x.jpg", true).unwrap();
    // (removed first: a hard link would change the source with it)
    std::fs::remove_file(dest.join("x.xmp")).unwrap();
    std::fs::write(dest.join("x.xmp"), xmp(4)).unwrap();
    assert!(finish(&placed).is_ok());
    assert_eq!(finish_sidecars(&placed, None).len(), 1);
    assert_eq!(files_under(&card), ["x.xmp"]);
    assert_eq!(std::fs::read_to_string(card.join("x.xmp")).unwrap(), xmp(2));
    let _ = std::fs::remove_dir_all(&base);
}

/// A sidecar whose backup is gone or changed by the time it would be removed stays at the source,
/// though the backup was there when its photo was removed.
#[test]
fn a_sidecar_whose_backup_is_gone_stays_at_the_source() {
    use crate::import_move::{backup_intact, finish, finish_sidecars, place};
    for (name, now) in [("gone", None), ("changed", Some(xmp(4))), ("intact", Some(xmp(2)))] {
        let base = temp_dir(&format!("sidecar-backup-{name}"));
        let (card, dest, backup) = (base.join("card"), base.join("dest"), base.join("bk"));
        for dir in [&card, &backup] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("x.jpg"), b"photo bytes").unwrap();
            std::fs::write(dir.join("x.xmp"), xmp(2)).unwrap();
        }
        let placed = place(&card.join("x.jpg"), &dest, "x.jpg", true).unwrap();
        backup_intact(&placed, &backup.join("x.jpg")).unwrap();
        finish(&placed).unwrap();
        std::fs::remove_file(backup.join("x.xmp")).unwrap();
        if let Some(text) = now {
            std::fs::write(backup.join("x.xmp"), text).unwrap();
        }
        let kept = finish_sidecars(&placed, Some(&backup.join("x.jpg")));
        let stays = name != "intact";
        assert_eq!(kept.len(), usize::from(stays), "{name}: {kept:?}");
        assert_eq!(card.join("x.xmp").exists(), stays, "{name}");
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Into the open library's Originals/ (default destination): the records are saved before the
/// sources go, and are there after reopening. Move needs somewhere to go and never browses.
#[test]
fn move_into_the_library_is_saved_before_sources_go() {
    let base = temp_dir("lib");
    let (card, lib) = (base.join("card"), base.join("lib"));
    write_png(&card.join("a.png"), 1);
    let mut s = session();
    let p = json!({"paths": [card.to_string_lossy()], "mode": "move"});
    assert!(s.execute("library.import", &p).is_err(), "no destination, no library");
    let browse = json!({"paths": [card.to_string_lossy()], "mode": "move", "local": true, "destination": base.join("x").to_string_lossy()});
    assert!(s.execute("library.import", &browse).is_err(), "browsing never moves");
    assert!(card.join("a.png").is_file());
    s.open_library(&lib, false).unwrap();
    let r = s.execute("library.import", &p).unwrap();
    assert_eq!(len(&r, "moved"), 1, "{r}");
    assert!(!card.join("a.png").exists());
    let want = lib.join("Originals").join("2026").join("2026-01-14").join("a.png");
    assert!(want.is_file());
    drop(s);
    let mut again = Session::new().with_fs();
    again.open_library(&lib, false).unwrap();
    assert_eq!(photo_paths(&again), [want.to_string_lossy()]);
    let _ = std::fs::remove_dir_all(&base);
}

/// Timing for issue #134 (not a pass/fail test): `cargo test -p lightcraft-engine --release
/// write_policy_timing -- --ignored --nocapture`. Writes N export-sized files durably (temp +
/// sync + rename) and atomically only, and copies N files verified byte for byte and against the
/// probe hash, alternating so a loaded machine affects both alike. `LIGHTCRAFT_BENCH_DIR` puts
/// the files on another volume (a USB drive or a NAS is where the difference shows).
#[test]
#[ignore]
fn write_policy_timing() {
    use crate::import_move::copy_verified;
    use lightcraft_catalog::safe_file::{write_atomic, write_atomic_nosync};
    use std::time::{Duration, Instant};
    let root = std::env::var_os("LIGHTCRAFT_BENCH_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let base = root.join(format!("lc-write-policy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let data = |n: usize, seed: u32| -> Vec<u8> { (0..n as u32).map(|i| (i.wrapping_add(seed).wrapping_mul(2_654_435_761) >> 11) as u8).collect() };
    let (n, size) = (200usize, 300 << 10);
    let (mut synced, mut unsynced) = (Duration::ZERO, Duration::ZERO);
    for i in 0..n {
        let b = data(size, i as u32);
        let t = Instant::now();
        write_atomic(&base.join(format!("sync-{i}.jpg")), &b).unwrap();
        synced += t.elapsed();
        let t = Instant::now();
        write_atomic_nosync(&base.join(format!("nosync-{i}.jpg")), &b).unwrap();
        unsynced += t.elapsed();
    }
    println!("export {n} × {} KB: write_atomic (synced) {synced:?}, write_atomic_nosync {unsynced:?}", size >> 10);
    let (n, size) = (40usize, 8 << 20);
    let card = base.join("card");
    std::fs::create_dir_all(&card).unwrap();
    let hashes: Vec<_> = (0..n)
        .map(|i| {
            let b = data(size, 7 * i as u32);
            std::fs::write(card.join(format!("{i}.raw")), &b).unwrap();
            lightcraft_preview::hash_bytes(&b)
        })
        .collect();
    let (mut bytewise, mut hashed) = (Duration::ZERO, Duration::ZERO);
    for (i, h) in hashes.iter().enumerate() {
        let src = card.join(format!("{i}.raw"));
        let t = Instant::now();
        copy_verified(&src, &base.join(format!("bytes-{i}.raw")), None).unwrap();
        bytewise += t.elapsed();
        let t = Instant::now();
        copy_verified(&src, &base.join(format!("hash-{i}.raw")), Some(*h)).unwrap();
        hashed += t.elapsed();
    }
    println!("copy {n} × {} MB: byte compare with the source {bytewise:?}, probe hash {hashed:?}", size >> 20);
    let _ = std::fs::remove_dir_all(&base);
}

/// Issue #367: Import → Copy wrote and verified one file after another on one thread. The copies
/// now run side by side, with the names, order, duplicates and reports a one-by-one copy gives:
/// like-named files take -1, -2… in file order (also against a file already there and a literal
/// `IMG_1-1`), and a file with the content of one copied earlier in the batch is its duplicate
/// (also while that copy is still under way).
#[test]
fn copies_run_side_by_side_with_the_same_outcome() {
    let base = temp_dir("parallel-copy");
    let (card, dest) = (base.join("card"), base.join("out"));
    write_png(&card.join("a/IMG_1.png"), 1);
    write_png(&card.join("a/IMG_2.png"), 2);
    write_png(&card.join("b/IMG_1.png"), 3);
    write_png(&card.join("b/IMG_1-1.png"), 4);
    write_png(&card.join("c/IMG_1.png"), 5);
    for i in 0..8u8 {
        write_png(&card.join(format!("d/p{i}.png")), 10 + i);
    }
    // the content of a file whose copy is still under way
    std::fs::create_dir_all(card.join("e")).unwrap();
    std::fs::copy(card.join("d/p3.png"), card.join("e/dup.png")).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("IMG_2.png"), b"someone else's file").unwrap();

    let mut s = session();
    inject(Fault::Slow);
    let r = s
        .execute(
            "library.import",
            &json!({"paths": [card.to_string_lossy()], "mode": "copy", "destination": dest.to_string_lossy(), "organize": "flat"}),
        )
        .unwrap();
    inject(Fault::None);
    let threads: std::collections::HashSet<_> = crate::import_move::copy_threads().into_iter().collect();
    if std::thread::available_parallelism().map_or(1, |n| n.get()) > 1 {
        assert!(threads.len() > 1, "copies ran on {} thread(s)", threads.len());
    }

    assert_eq!(len(&r, "imported"), 13, "{r}");
    assert_eq!(len(&r, "failed"), 0, "{r}");
    assert_eq!(len(&r, "duplicates"), 1, "{r}");
    assert_eq!(r["duplicates"][0]["reason"], "content");
    assert!(r["duplicates"][0]["path"].as_str().unwrap().ends_with("dup.png"), "{r}");
    // the order of a one-by-one copy (files in name order), each verified
    let expect = [
        ("a/IMG_1.png", "IMG_1.png"),
        ("a/IMG_2.png", "IMG_2-1.png"),
        ("b/IMG_1-1.png", "IMG_1-1.png"),
        ("b/IMG_1.png", "IMG_1-2.png"),
        ("c/IMG_1.png", "IMG_1-3.png"),
    ];
    for (src, dst) in expect {
        assert_eq!(std::fs::read(dest.join(dst)).unwrap(), std::fs::read(card.join(src)).unwrap(), "{src} → {dst}");
    }
    for i in 0..8 {
        assert_eq!(std::fs::read(dest.join(format!("p{i}.png"))).unwrap(), std::fs::read(card.join(format!("d/p{i}.png"))).unwrap());
    }
    assert_eq!(std::fs::read(dest.join("IMG_2.png")).unwrap(), b"someone else's file");
    assert_eq!(files_under(&dest).len(), 14, "{:?}", files_under(&dest));
    // the duplicate names the photo copied from the same content (d/p3); ids follow the file order
    let ids: Vec<u64> = r["imported"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "{ids:?}");
    assert_eq!(r["duplicates"][0]["existing"], ids[8], "{r}");
    let first = s.catalog.photo(lightcraft_catalog::PhotoId(ids[0])).unwrap();
    assert_eq!(first.file_name, "IMG_1.png");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn finish_keeps_the_original_when_the_copy_changed_to_the_same_length() {
    use crate::import_move::{finish, place};
    let base = temp_dir("finish-recheck");
    let (src, dest) = (base.join("card/IMG_1.jpg"), base.join("dest"));
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, b"original bytes").unwrap();
    inject(Fault::NoLink);
    let placed = place(&src, &dest, "IMG_1.jpg", true).unwrap();
    // unchanged copy: the original goes
    assert!(finish(&placed).is_ok());
    assert!(!src.exists());
    // a copy replaced by other bytes of the same length: the original stays
    std::fs::write(&src, b"original bytes").unwrap();
    let placed = place(&src, &dest, "IMG_1.jpg", true).unwrap();
    std::fs::write(&placed.dst, b"different byte").unwrap();
    assert!(finish(&placed).is_err());
    assert_eq!(std::fs::read(&src).unwrap(), b"original bytes");
    // an original edited meanwhile to other bytes of the same length: it stays too
    let placed = place(&src, &dest, "IMG_1.jpg", true).unwrap();
    std::fs::write(&src, b"edited  bytes!").unwrap();
    assert!(finish(&placed).is_err());
    assert_eq!(std::fs::read(&src).unwrap(), b"edited  bytes!");
    inject(Fault::None);
    let _ = std::fs::remove_dir_all(&base);
}

/// A backup copy (the `backup` param) mirrors the destination: the same folders and names the
/// import gave the main copies — the folder template, the rename template and its numbers, and the
/// `-1` a taken name got — not a folder of its own, and a Move's sidecars come along.
#[test]
fn a_backup_copy_mirrors_the_destination() {
    let base = temp_dir("backup-mirror");
    let (card, dest, backup) = (base.join("card"), base.join("Photos"), base.join("Backup"));
    write_png(&card.join("a.png"), 1);
    write_png(&card.join("b.png"), 2);
    // someone else's file holds the first name in the destination: the copy is numbered, and so is its backup
    let taken = dest.join("2026/20260114/20260114_001.png");
    std::fs::create_dir_all(taken.parent().unwrap()).unwrap();
    std::fs::write(&taken, b"someone else's file").unwrap();
    let mut s = session();
    let r = s
        .execute(
            "library.import",
            &json!({"paths": [card.to_string_lossy()], "mode": "copy", "destination": dest.to_string_lossy(), "backup": backup.to_string_lossy(),
                    "organize": "{date:%Y}/{date:%Y%m%d}", "rename": "{date:%Y%m%d}_{seq:3}"}),
        )
        .unwrap();
    assert_eq!(len(&r, "imported"), 2, "{r}");
    assert_eq!(len(&r, "backups"), 2, "{r}");
    assert_eq!(len(&r, "backupFailed"), 0, "{r}");
    let copies: Vec<String> = files_under(&dest).into_iter().filter(|f| *f != "2026/20260114/20260114_001.png").collect();
    assert_eq!(copies.len(), 2);
    assert!(copies.iter().any(|f| f.ends_with("_001-1.png")), "the taken name was numbered: {copies:?}");
    assert_eq!(files_under(&backup), copies, "the same folders and names as the main copies");
    for f in &copies {
        assert_eq!(std::fs::read(backup.join(f)).unwrap(), std::fs::read(dest.join(f)).unwrap(), "{f}");
    }
    // the library uses the main copies, never the backup
    assert!(photo_paths(&s).iter().all(|p| Path::new(p).starts_with(&dest)), "{:?}", photo_paths(&s));

    // Move: the sidecar beside the moved photo is backed up beside its backup
    let (card2, dest2, backup2) = (base.join("card2"), base.join("Photos2"), base.join("Backup2"));
    write_png(&card2.join("c.png"), 3);
    std::fs::write(card2.join("c.xmp"), xmp(4)).unwrap();
    let r = import_move(&mut s, &[&card2], &dest2, json!({"organize": "flat", "backup": backup2.to_string_lossy()}));
    assert_eq!(len(&r, "moved"), 1, "{r}");
    assert_eq!(files_under(&backup2), files_under(&dest2));
    assert_eq!(files_under(&backup2), ["c.png", "c.xmp"]);
    assert_eq!(files_under(&card2), Vec::<String>::new(), "a backed-up move empties the card");
    let _ = std::fs::remove_dir_all(&base);
}

/// A backup copy gets the check the main copy gets: one that comes out different is removed and
/// reported, the photo is still imported, and a Move keeps that photo's original, so the card never
/// loses a photo that has one copy only. A different file already at the backup's place is left
/// alone (and not given another name, which would break the mirror); the same file counts.
#[test]
fn a_bad_backup_copy_is_caught_and_a_move_keeps_its_original() {
    for mode in ["copy", "move"] {
        let base = temp_dir(&format!("backup-bad-{mode}"));
        let (card, dest, backup) = (base.join("card"), base.join("out"), base.join("bk"));
        write_png(&card.join("a.png"), 5);
        let bytes = std::fs::read(card.join("a.png")).unwrap();
        let mut s = session();
        inject(Fault::CorruptBackup);
        let r = s.execute(
            "library.import",
            &json!({"paths": [card.to_string_lossy()], "mode": mode, "destination": dest.to_string_lossy(), "backup": backup.to_string_lossy(), "organize": "flat"}),
        );
        inject(Fault::None);
        let r = r.unwrap();
        assert_eq!(len(&r, "imported"), 1, "{mode}: {r}");
        assert_eq!(len(&r, "backups"), 0, "{mode}: {r}");
        assert_eq!(len(&r, "backupFailed"), 1, "{mode}: {r}");
        assert!(r["backupFailed"][0]["reason"].as_str().unwrap().contains("differs"), "{r}");
        assert_eq!(files_under(&backup), Vec::<String>::new(), "{mode}: no bad backup left");
        assert_eq!(std::fs::read(dest.join("a.png")).unwrap(), bytes, "{mode}: the main copy is good");
        assert_eq!(std::fs::read(card.join("a.png")).unwrap(), bytes, "{mode}: the original stays");
        if mode == "move" {
            assert_eq!(len(&r, "moved"), 0, "{r}");
            assert!(r["kept"][0]["reason"].as_str().unwrap().contains("no backup copy"), "{r}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    // a backup folder that is the card itself: the original sits at the backup's place with the same
    // bytes, but it is the file being moved, not a backup of it, so it is kept
    let base = temp_dir("backup-is-source");
    let (card, dest) = (base.join("card"), base.join("out"));
    write_png(&card.join("a.png"), 9);
    let mut s = session();
    let r = import_move(&mut s, &[&card], &dest, json!({"organize": "flat", "backup": card.to_string_lossy()}));
    assert_eq!(len(&r, "imported"), 1, "{r}");
    assert_eq!(len(&r, "backups"), 0, "{r}");
    assert!(r["backupFailed"][0]["reason"].as_str().unwrap().contains("the file being imported"), "{r}");
    assert_eq!(len(&r, "moved"), 0, "{r}");
    assert!(card.join("a.png").is_file(), "the original stays: {r}");
    let _ = std::fs::remove_dir_all(&base);

    let base = temp_dir("backup-taken");
    let (card, dest, backup) = (base.join("card"), base.join("out"), base.join("bk"));
    write_png(&card.join("a.png"), 6);
    write_png(&card.join("b.png"), 7);
    std::fs::create_dir_all(&backup).unwrap();
    std::fs::write(backup.join("a.png"), b"another file").unwrap();
    std::fs::copy(card.join("b.png"), backup.join("b.png")).unwrap();
    let mut s = session();
    let r = s
        .execute(
            "library.import",
            &json!({"paths": [card.to_string_lossy()], "mode": "copy", "destination": dest.to_string_lossy(), "backup": backup.to_string_lossy(), "organize": "flat"}),
        )
        .unwrap();
    assert_eq!(len(&r, "imported"), 2, "{r}");
    assert_eq!(len(&r, "backups"), 1, "the identical file counts: {r}");
    assert_eq!(len(&r, "backupFailed"), 1, "{r}");
    assert!(r["backupFailed"][0]["reason"].as_str().unwrap().contains("different file"), "{r}");
    assert_eq!(std::fs::read(backup.join("a.png")).unwrap(), b"another file", "left as it was");
    assert_eq!(files_under(&backup), ["a.png", "b.png"], "no renamed backup");
    let _ = std::fs::remove_dir_all(&base);
}

/// A backup folder is refused where it could not be honest: adding in place copies nothing, and a
/// folder that is the destination, or inside it, or holds it, could put the backup on the main
/// copies themselves and count it as made.
#[test]
fn a_backup_folder_that_cannot_be_a_backup_is_refused() {
    let base = temp_dir("backup-refused");
    let (card, dest) = (base.join("card"), base.join("out"));
    write_png(&card.join("a.png"), 8);
    let mut s = session();
    let run = |s: &mut Session, mode: &str, backup: &Path| {
        s.execute(
            "library.import",
            &json!({"paths": [card.to_string_lossy()], "mode": mode, "destination": dest.to_string_lossy(), "backup": backup.to_string_lossy()}),
        )
    };
    assert!(run(&mut s, "add", &base.join("bk")).is_err());
    // (the last one goes through a folder that doesn't exist yet and back out of it, into the destination)
    for b in [dest.clone(), dest.join("bk"), base.clone(), base.join("not-yet").join("..").join("out").join("bk")] {
        let e = run(&mut s, "copy", &b).unwrap_err().to_string();
        assert!(e.contains("outside the destination"), "{}: {e}", b.display());
    }
    assert_eq!(s.catalog.len(), 0);
    assert_eq!(files_under(&card), ["a.png"]);
    let _ = std::fs::remove_dir_all(&base);
}

/// A backup folder inside the destination is refused however the two are spelled: here the
/// destination's first folder doesn't exist, and the backup reaches it through folders that do and
/// back out with `..`. On Windows the two then resolved to different forms of the drive (`C:\` and
/// `\?\C:\`) and passed as separate; letter case doesn't tell Windows folders apart either.
#[test]
fn a_backup_inside_a_destination_that_does_not_exist_yet_is_refused() {
    use crate::import::{ImportMode, backup_folder_error};
    let tmp = std::env::temp_dir();
    let top = tmp.ancestors().last().unwrap().to_path_buf();
    let absent = format!("lc-not-there-{}", std::process::id());
    let dest = top.join(&absent).join("out");
    assert!(!top.join(&absent).exists());
    let up = tmp.components().count();
    let backup = (0..up).fold(tmp.clone(), |p, _| p.join("..")).join(&absent).join("out").join("bk");
    assert!(backup_folder_error(ImportMode::Copy, true, Some(&dest), &backup).is_some(), "{}", backup.display());
    // the same folder in other letter case: the same folder on Windows, another one elsewhere
    let shouted = top.join(absent.to_uppercase()).join("OUT").join("bk");
    assert_eq!(backup_folder_error(ImportMode::Copy, true, Some(&dest), &shouted).is_some(), cfg!(windows), "{}", shouted.display());
    // a folder beside the destination is still a backup folder, also when it is named through it
    assert!(backup_folder_error(ImportMode::Copy, true, Some(&dest), &top.join(&absent).join("bk")).is_none());
    let beside = dest.join("..").join("bk");
    assert!(backup_folder_error(ImportMode::Copy, true, Some(&dest), &beside).is_none(), "{}", beside.display());
}

/// A Move looks at the backup again before it removes the original: a backup made with the copy
/// and gone by the time the library is saved (a backup drive unplugged meanwhile) keeps the
/// original, as a backup that failed does.
#[test]
fn a_move_keeps_the_original_when_its_backup_is_gone_before_the_end() {
    use crate::import::{ImportJob, ImportMode, ImportOptions, Organize, commit_prepared};
    let base = temp_dir("backup-gone");
    let (card, dest, backup) = (base.join("card"), base.join("out"), base.join("bk"));
    write_png(&card.join("a.png"), 11);
    let mut s = session();
    let opts = ImportOptions {
        mode: ImportMode::Move,
        destination: Some(dest.to_string_lossy().to_string()),
        backup: Some(backup.to_string_lossy().to_string()),
        organize: Organize::Flat,
        ..Default::default()
    };
    let mut job = ImportJob::new(&mut s, opts).unwrap();
    let prepared = job.prepare(&[card.to_string_lossy().to_string()], &std::sync::atomic::AtomicBool::new(false));
    assert!(backup.join("a.png").is_file(), "the backup was made with the copy");
    std::fs::remove_file(backup.join("a.png")).unwrap();
    let r = serde_json::to_value(commit_prepared(&mut s, &job.opts, job.now(), prepared).unwrap()).unwrap();
    assert_eq!(len(&r, "imported"), 1, "{r}");
    assert_eq!(len(&r, "moved"), 0, "{r}");
    assert!(r["kept"][0]["reason"].as_str().unwrap().contains("no backup copy"), "{r}");
    assert!(card.join("a.png").is_file(), "the original stays: {r}");
    let _ = std::fs::remove_dir_all(&base);
}

/// A synchronous Copy prepares the entire card before committing. Its verified outputs
/// must not consume one descriptor each. Limit only the child running this test.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn copy_import_can_exceed_the_descriptor_limit() {
    use rustix::process::{Resource, getrlimit, setrlimit};

    const CHILD: &str = "LIGHTCRAFT_TEST_COPY_DESCRIPTOR_LIMIT";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::import_move::copy_import_can_exceed_the_descriptor_limit", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains(CHILD), "the import child did not run");
        return;
    }
    let mut limit = getrlimit(Resource::Nofile);
    limit.current = Some(limit.current.unwrap_or(64).min(64));
    setrlimit(Resource::Nofile, limit).unwrap();
    let dir = super::TestDir::new("copy-descriptors");
    let card = dir.join("card");
    for i in 0..80 {
        write_png(&card.join(format!("{i}.png")), i);
    }
    let mut s = session();
    let p = json!({"paths":[card],"mode":"copy","destination":dir.join("dest"), "organize":"flat"});
    let r = s.execute("library.import", &p).unwrap();
    assert_eq!(len(&r, "failed"), 0, "{r}");
    assert_eq!(len(&r, "imported"), std::fs::read_dir(card).unwrap().count());
    println!("{CHILD}");
}

/// A rollback removes the files `place` made, and leaves one that another process put at the same path since (the
/// photo or its sidecar), so it never deletes what is not ours.
#[test]
fn a_rollback_leaves_a_file_that_replaced_the_placed_one() {
    let dir = temp_dir("rollback-replaced");
    let (src, dst) = (dir.join("in"), dir.join("out"));
    write_png(&src.join("a.png"), 1);
    write_png(&src.join("b.png"), 2);
    std::fs::write(src.join("a.png.xmp"), xmp(3)).unwrap();
    std::fs::write(src.join("b.png.xmp"), xmp(4)).unwrap();
    let untouched = crate::import_move::place(&src.join("a.png"), &dst, "a.png", true).unwrap();
    let replaced = crate::import_move::place(&src.join("b.png"), &dst, "b.png", true).unwrap();
    assert_eq!((untouched.sidecars.len(), replaced.sidecars.len()), (1, 1));
    // another file takes each path of `b.png`: written elsewhere and moved over it, as an editor saves
    for (path, bytes) in [(&replaced.dst, b"other photo".to_vec()), (&replaced.sidecars[0].dst, b"other sidecar".to_vec())] {
        let tmp = dir.join("tmp");
        std::fs::write(&tmp, &bytes).unwrap();
        std::fs::rename(&tmp, path).unwrap();
    }
    crate::import_move::rollback(&untouched);
    crate::import_move::rollback(&replaced);
    assert!(!untouched.dst.exists() && !untouched.sidecars[0].dst.exists(), "what was placed is removed");
    assert_eq!(std::fs::read(&replaced.dst).unwrap(), b"other photo");
    assert_eq!(std::fs::read(&replaced.sidecars[0].dst).unwrap(), b"other sidecar");
    assert!(src.join("b.png").exists(), "the source is never touched");
    let _ = std::fs::remove_dir_all(dir);
}
