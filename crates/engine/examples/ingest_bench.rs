//! How fast folders are added in place: `cargo run --release -p lightcraft-engine --example ingest_bench [files] [raws]`.
//! Writes small JPEGs and raws of 24 MB (sparse files: the samples take no room) to a temporary folder, adds each lot to a
//! library on the disk, then adds it again.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use craft_tiff::tags::{self as t, photometric};
use craft_tiff::{ByteOrder, IfdBuilder, ImageData, TiffWriter, Value};
use lightcraft_codecs::{ChromaSubsampling, EncodeImage, EncodeMeta, Samples, encode_jpeg};
use lightcraft_engine::Session;
use lightcraft_engine::ingest::disk::{Disk, Files};
use serde_json::json;

type Failure = Box<dyn std::error::Error>;

const PER_FOLDER: usize = 500;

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
    let rgb: Vec<u8> = (0..w * h * 3).map(|i| ((i * 7) ^ (i >> 9)) as u8).collect();
    let block = TiffWriter::new(ByteOrder::Little, false).write(&[exif()])?;
    let img = EncodeImage { width: w, height: h, channels: 3, samples: Samples::U8(&rgb) };
    Ok(encode_jpeg(&img, 80, ChromaSubsampling::default(), &EncodeMeta { exif: Some(&block), ..Default::default() })?)
}

/// A raw as cameras lay it out: metadata in the first directory, the sensor's samples in one below it.
fn raw() -> Result<Vec<u8>, Failure> {
    let (w, h) = (4000u32, 3000u32);
    let mut cfa = IfdBuilder::new();
    cfa.set(t::NEW_SUBFILE_TYPE, Value::Long(vec![0]));
    cfa.set(t::IMAGE_WIDTH, Value::Long(vec![w]));
    cfa.set(t::IMAGE_LENGTH, Value::Long(vec![h]));
    cfa.set(t::BITS_PER_SAMPLE, Value::Short(vec![14]));
    cfa.set(t::COMPRESSION, Value::Short(vec![1]));
    cfa.set(t::PHOTOMETRIC, Value::Short(vec![photometric::CFA]));
    cfa.set(t::SAMPLES_PER_PIXEL, Value::Short(vec![1]));
    cfa.set(t::CFA_REPEAT_PATTERN_DIM, Value::Short(vec![2, 2]));
    cfa.set(t::CFA_PATTERN_EP, Value::Byte(vec![0, 1, 1, 2]));
    let strip = (w * h * 2) as usize;
    cfa.set_image(ImageData::Strips { rows_per_strip: h, strips: vec![vec![0x11; strip]] });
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

/// Each raw is written up to where its samples begin and at its very end; the file system makes up the rest.
fn write_raws(dir: &Path, files: usize) -> Result<(), Failure> {
    let whole = raw()?;
    let run = whole.windows(4096).position(|w| w.iter().all(|b| *b == 0x11)).ok_or("no samples")?;
    let samples_end = whole.len() - whole.iter().rev().position(|b| *b == 0x11).ok_or("no samples")?;
    for n in 0..files {
        let folder = dir.join(format!("{:04}", n / PER_FOLDER));
        std::fs::create_dir_all(&folder)?;
        let mut file = File::create(folder.join(format!("DSC{n:06}.ARW")))?;
        file.write_all(&whole[..run])?;
        file.write_all(&(n as u64 + 1).to_le_bytes())?;
        file.seek(SeekFrom::Start(samples_end as u64))?;
        file.write_all(&whole[samples_end..])?;
        file.set_len(whole.len() as u64)?;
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
    Ok(())
}

fn main() -> Result<(), Failure> {
    let mut args = std::env::args().skip(1).map(|a| a.parse::<usize>());
    let jpegs = args.next().transpose()?.unwrap_or(20_000);
    let raws = args.next().transpose()?.unwrap_or(2_000);
    let dir = std::env::temp_dir().join(format!("ingest-bench-{}", std::process::id()));
    let result = (|| {
        write_jpegs(&dir.join("jpeg"), jpegs)?;
        measure("JPEG", &dir.join("jpeg"), &dir.join("library-jpeg"), jpegs)?;
        write_raws(&dir.join("raw"), raws)?;
        measure("raw", &dir.join("raw"), &dir.join("library-raw"), raws)
    })();
    std::fs::remove_dir_all(&dir)?;
    result
}
