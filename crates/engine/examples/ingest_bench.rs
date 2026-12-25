//! How fast folders are added in place: `cargo run --release -p lightcraft-engine --example ingest_bench [files] [raws]`.
//! Writes small JPEGs and raws of 24 MB (sparse files: the samples take no room) to a temporary folder, adds each lot to a
//! library on the disk, then adds it again, and one folder of it with `library.import` to compare. With a folder in place
//! of the numbers, adds that one (to a library that is thrown away) and says how fast each tenth of it went.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use craft_tiff::tags::{self as t, photometric};
use craft_tiff::{ByteOrder, IfdBuilder, TiffWriter, Value};
use lightcraft_codecs::{ChromaSubsampling, EncodeImage, EncodeMeta, Samples, encode_jpeg};
use lightcraft_engine::Session;
use lightcraft_engine::ingest::disk::{Disk, Files};
use serde_json::json;

type Failure = Box<dyn std::error::Error>;

const PER_FOLDER: usize = 500;
/// The raws' size in pixels, compressed to a byte each as most cameras of this make do.
const RAW: (u32, u32) = (6048, 4024);
const COMPRESSED: u16 = 32767;
const SAMPLES: u32 = RAW.0 * RAW.1;
const SAMPLES_AT: u32 = 32 * 1024;

fn exif() -> IfdBuilder {
    let mut exif = IfdBuilder::new();
    exif.set(t::DATE_TIME_ORIGINAL, Value::Ascii("2021:07:04 09:08:07".into()));
    exif.set(t::ISO_SPEED, Value::Short(vec![800]));
    let mut ifd0 = IfdBuilder::new();
    ifd0.set(t::MAKE, Value::Ascii("SONY".into()));
    ifd0.set(t::MODEL, Value::Ascii("ILCE-7M3".into()));
    ifd0.set_child(t::EXIF_IFD, exif);
    ifd0
}

fn jpeg() -> Result<Vec<u8>, Failure> {
    let (w, h) = (640u32, 427u32);
    let rgb: Vec<u8> = (0..h).flat_map(|y| (0..w * 3).map(move |x| (y / 3 + x / 9 + (x / 24 * y / 16) % 13) as u8)).collect();
    let block = TiffWriter::new(ByteOrder::Little, false).write(&[exif()])?;
    let img = EncodeImage { width: w, height: h, channels: 3, samples: Samples::U8(&rgb) };
    Ok(encode_jpeg(&img, 80, ChromaSubsampling::default(), &EncodeMeta { exif: Some(&block), ..Default::default() })?)
}

/// A raw up to its sensor's samples, laid out as cameras do: the metadata in the first directory, the samples' place in one
/// below it, and the samples themselves, [`SAMPLES`] bytes from [`SAMPLES_AT`], after everything else.
fn raw() -> Result<Vec<u8>, Failure> {
    let (w, h) = RAW;
    let mut cfa = IfdBuilder::new();
    cfa.set(t::NEW_SUBFILE_TYPE, Value::Long(vec![0]));
    cfa.set(t::IMAGE_WIDTH, Value::Long(vec![w]));
    cfa.set(t::IMAGE_LENGTH, Value::Long(vec![h]));
    cfa.set(t::BITS_PER_SAMPLE, Value::Short(vec![8]));
    cfa.set(t::COMPRESSION, Value::Short(vec![COMPRESSED]));
    cfa.set(t::PHOTOMETRIC, Value::Short(vec![photometric::CFA]));
    cfa.set(t::SAMPLES_PER_PIXEL, Value::Short(vec![1]));
    cfa.set(t::CFA_REPEAT_PATTERN_DIM, Value::Short(vec![2, 2]));
    cfa.set(t::CFA_PATTERN_EP, Value::Byte(vec![0, 1, 1, 2]));
    cfa.set(t::ROWS_PER_STRIP, Value::Long(vec![h]));
    cfa.set(t::STRIP_OFFSETS, Value::Long(vec![SAMPLES_AT]));
    cfa.set(t::STRIP_BYTE_COUNTS, Value::Long(vec![SAMPLES]));
    let mut ifd0 = exif();
    ifd0.add_sub_ifd(cfa);
    Ok(TiffWriter::new(ByteOrder::Little, false).write(&[ifd0])?)
}

fn write_jpegs(dir: &Path, files: usize) -> Result<(), Failure> {
    let jpeg = jpeg()?;
    for n in 0..files {
        let folder = dir.join(format!("{:04}", n / PER_FOLDER));
        std::fs::create_dir_all(&folder)?;
        let mut bytes = jpeg.clone();
        // (after the end of the picture: every file its own)
        bytes.extend(n.to_le_bytes());
        std::fs::write(folder.join(format!("IMG_{n:06}.JPG")), bytes)?;
    }
    Ok(())
}

/// Each raw is written up to its samples, and its number among them; the file system makes up the rest.
fn write_raws(dir: &Path, files: usize) -> Result<(), Failure> {
    let tables = raw()?;
    for n in 0..files {
        let folder = dir.join(format!("{:04}", n / PER_FOLDER));
        std::fs::create_dir_all(&folder)?;
        let mut file = File::create(folder.join(format!("DSC{n:06}.ARW")))?;
        file.write_all(&tables)?;
        file.seek(SeekFrom::Start(SAMPLES_AT.into()))?;
        file.write_all(&(n as u64 + 1).to_le_bytes())?;
        file.set_len(u64::from(SAMPLES_AT) + u64::from(SAMPLES))?;
    }
    Ok(())
}

fn first_file(dir: &Path) -> Result<PathBuf, Failure> {
    let folder = std::fs::read_dir(dir)?.next().ok_or("no folder")??.path();
    Ok(std::fs::read_dir(folder)?.next().ok_or("no file")??.path())
}

fn measure(what: &str, photos: &Path, library: &Path, files: usize) -> Result<(), Failure> {
    let sample = first_file(photos)?;
    let size = std::fs::metadata(&sample)?.len();
    let read = Files::default().probe(&sample, &Default::default()).map_err(|r| format!("{r:?}"))?.read;
    println!("{what}: {files} files of {:.1} KB, {:.1} KB read of each", size as f64 / 1e3, read as f64 / 1e3);
    let mut s = Session::new();
    s.open_library(library, false)?;
    for round in ["added", "added again"] {
        let begun = Instant::now();
        let v = s.execute("ingest.start", &json!({"paths": [photos], "wait": true}))?;
        let took = begun.elapsed().as_secs_f64();
        let last = &v["last"];
        println!(
            "  {round}: {:.0} files/s ({took:.2} s; {} added, {} here, {} not added)",
            files as f64 / took,
            last["added"],
            last["here"],
            last["refused"]
        );
    }
    // one folder of them the other way, which reads every file whole
    let folder = sample.parent().ok_or("no folder")?;
    let mut s = Session::new().with_fs();
    s.open_library(library.with_extension("whole"), false)?;
    let begun = Instant::now();
    let v = s.execute("library.import", &json!({"paths": [folder]}))?;
    let imported = v["imported"].as_array().map_or(0, Vec::len);
    println!("  library.import, one folder: {:.0} files/s ({imported} added)", imported as f64 / begun.elapsed().as_secs_f64());
    Ok(())
}

/// Add the photos in `folder`, and say how fast it went from start to end.
fn measure_folder(folder: &Path, library: &Path) -> Result<(), Failure> {
    let mut s = Session::new();
    s.open_library(library, false)?;
    s.execute("ingest.start", &json!({"paths": [folder]}))?;
    let begun = Instant::now();
    let mut reached = vec![(0.0, 0)];
    while s.execute("ingest.pump", &json!({"budgetMs": 100}))?["active"] == true {
        reached.push((begun.elapsed().as_secs_f64(), s.catalog.len()));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    reached.push((begun.elapsed().as_secs_f64(), s.catalog.len()));
    println!("{}", s.execute("ingest.state", &json!({}))?["last"]);
    let all = s.catalog.len();
    let at = |part: usize| reached.iter().find(|(_, n)| *n >= all * part / 10).copied().unwrap_or_default();
    for part in 1..=10 {
        let ((from, a), (to, b)) = (at(part - 1), at(part));
        println!("  {:>3} %: {:.0} photos/s", part * 10, (b - a) as f64 / (to - from).max(1e-9));
    }
    Ok(())
}

fn main() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |at: usize, usual: usize| args.get(at).map_or(Ok(usual), |a| a.parse::<usize>());
    let dir = std::env::temp_dir().join(format!("ingest-bench-{}", std::process::id()));
    let folder = args.first().map(Path::new).filter(|p| p.is_dir());
    let result = match folder {
        Some(folder) => measure_folder(&folder.canonicalize()?, &dir.join("library")),
        None => (|| {
            let (jpegs, raws) = (number(0, 10_000)?, number(1, 2_000)?);
            write_jpegs(&dir.join("jpeg"), jpegs)?;
            measure("JPEG", &dir.join("jpeg"), &dir.join("library-jpeg"), jpegs)?;
            write_raws(&dir.join("raw"), raws)?;
            measure("raw", &dir.join("raw"), &dir.join("library-raw"), raws)
        })(),
    };
    std::fs::remove_dir_all(&dir)?;
    result
}
