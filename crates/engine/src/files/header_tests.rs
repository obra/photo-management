//! A file read in part says what the whole file says, for every way of reading one in part.

use std::io;

use craft_tiff::tags::{self as t, photometric};
use craft_tiff::{ByteOrder, IfdBuilder, ImageData, TiffWriter, Value};
use lightcraft_codecs::{ChromaSubsampling, EncodeImage, EncodeMeta, TiffCompression};

use super::{HeaderError, ReadAt, probe_header, quick_hash, quick_hash_of};
use crate::files::probe_bytes;
use crate::media::ProbeInfo;

const XMP: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4" xmp:Label="Red"/></rdf:RDF></x:xmpmeta>"#;

/// A file in memory that counts what is read of it.
struct Counted<'a> {
    bytes: &'a [u8],
    read: u64,
    calls: usize,
}

impl ReadAt for Counted<'_> {
    fn size(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(&mut self, at: u64, into: &mut [u8]) -> io::Result<()> {
        let at = at as usize;
        into.copy_from_slice(self.bytes.get(at..at + into.len()).ok_or(io::ErrorKind::UnexpectedEof)?);
        self.read += into.len() as u64;
        self.calls += 1;
        Ok(())
    }
}

fn counted(bytes: &[u8]) -> Counted<'_> {
    Counted { bytes, read: 0, calls: 0 }
}

fn exif(make: &str, model: &str) -> IfdBuilder {
    let mut exif = IfdBuilder::new();
    exif.set(t::DATE_TIME_ORIGINAL, Value::Ascii("2021:07:04 09:08:07".into()));
    exif.set(t::ISO_SPEED, Value::Short(vec![800]));
    let mut ifd0 = IfdBuilder::new();
    ifd0.set(t::MAKE, Value::Ascii(make.into()));
    ifd0.set(t::MODEL, Value::Ascii(model.into()));
    ifd0.set(t::ORIENTATION, Value::Short(vec![6]));
    ifd0.set_child(t::EXIF_IFD, exif);
    ifd0
}

fn exif_block() -> Vec<u8> {
    TiffWriter::new(ByteOrder::Little, false).write(&[exif("Canon", "Canon EOS R5")]).unwrap()
}

/// Samples nothing compresses, so a small picture makes a large file.
fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x2545_f491u32;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 11) as u8
        })
        .collect()
}

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let rgb = noise((w * h * 3) as usize);
    let exif = exif_block();
    let meta = EncodeMeta { exif: Some(&exif), xmp: Some(XMP), ..Default::default() };
    let img = EncodeImage { width: w, height: h, channels: 3, samples: lightcraft_codecs::Samples::U8(&rgb) };
    lightcraft_codecs::encode_jpeg(&img, 95, ChromaSubsampling::default(), &meta).unwrap()
}

/// A raw as cameras lay it out: IFD0 with the metadata, the sensor's samples in a SubIFD. The last 24 columns are masked.
fn raw(make: &str, model: &str, w: u32, h: u32) -> Vec<u8> {
    let mut samples: Vec<u8> = noise((w * h * 2) as usize);
    for (i, s) in samples.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let masked = i as u32 % w >= w - 24;
        *s = (if masked { 3 } else { 1000 + (u16::from_le_bytes(*s) & 0x1fff) }).to_le_bytes();
    }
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
    cfa.set_image(ImageData::Strips { rows_per_strip: h, strips: vec![samples] });
    let mut ifd0 = exif(make, model);
    ifd0.add_sub_ifd(cfa);
    TiffWriter::new(ByteOrder::Little, false).write(&[ifd0]).unwrap()
}

fn scan(w: u32, h: u32) -> Vec<u8> {
    let rgb = noise((w * h * 3) as usize);
    let img = EncodeImage { width: w, height: h, channels: 3, samples: lightcraft_codecs::Samples::U8(&rgb) };
    lightcraft_codecs::encode_tiff(&img, TiffCompression::None, &EncodeMeta { xmp: Some(XMP), ..Default::default() }).unwrap()
}

/// A layered PSD: `layers` bytes of layer data before a small uncompressed picture.
fn psd(layers: usize) -> Vec<u8> {
    let mut resource = b"8BIM".to_vec();
    resource.extend(1060u16.to_be_bytes()); // XMP
    resource.extend([0, 0]);
    resource.extend((XMP.len() as u32).to_be_bytes());
    resource.extend(XMP.as_bytes());
    if resource.len() % 2 == 1 {
        resource.push(0);
    }
    let mut b = b"8BPS\0\x01\0\0\0\0\0\0\0\x03".to_vec();
    b.extend(40u32.to_be_bytes());
    b.extend(60u32.to_be_bytes());
    b.extend([0, 8, 0, 3]);
    b.extend(0u32.to_be_bytes());
    b.extend((resource.len() as u32).to_be_bytes());
    b.extend(resource);
    b.extend((layers as u32).to_be_bytes());
    // (an empty layer list, then global mask data and blocks no metadata reader looks at)
    b.extend(vec![0; layers]);
    b.extend([0, 0]);
    b.extend(noise(40 * 60 * 3));
    b
}

/// Probing `bytes` in part gives what probing them whole gives, from no more than `share` percent of them.
fn assert_same(name: &str, bytes: &[u8], share: u64) {
    let mut whole = probe_bytes(name, bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
    whole.content_hash = None;
    let mut file = counted(bytes);
    let part = probe_header(name, &mut file).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    assert_eq!(format!("{:?}", part.info), format!("{whole:?}"), "{name}");
    assert_eq!(part.read, file.read, "{name}");
    assert!(part.read * 100 <= bytes.len() as u64 * share, "{name}: read {} of {} bytes", part.read, bytes.len());
    assert!(file.calls <= 8, "{name}: {} reads", file.calls);
    assert_eq!(part.quick_hash, quick_hash(bytes.len() as u64, bytes, &bytes[bytes.len() - 65536..]), "{name}");
}

#[test]
fn files_read_in_part_say_what_the_whole_file_says() {
    assert_same("a.jpg", &jpeg(1600, 1200), 12);
    assert_same("a.tif", &scan(1400, 1200), 10);
    assert_same("a.psd", &psd(6 << 20), 10);
    // (a Sony's header reader leaves the samples alone, a Nikon's looks at the first rows)
    assert_same("a.arw", &raw("SONY", "ILCE-7M4", 2400, 1600), 10);
    assert_same("a.nef", &raw("NIKON CORPORATION", "NIKON Z 6", 1800, 3000), 15);
    let dng = {
        let whole = lightcraft_raw::decode(&raw("SONY", "ILCE-7M4", 2400, 1600)).unwrap();
        let options = lightcraft_raw::DngWriteOptions { compression: lightcraft_raw::DngCompression::Uncompressed, ..Default::default() };
        lightcraft_raw::write_dng(&whole, &options).unwrap()
    };
    assert_same("a.dng", &dng, 10);
}

#[test]
fn a_nef_keeps_the_masked_columns_out_of_its_size() {
    // what makes a NEF's samples worth reading at all: without them the photo would be 24 columns too wide
    let bytes = raw("NIKON CORPORATION", "NIKON Z 6", 1800, 3000);
    let info = probe_header("a.nef", &mut counted(&bytes)).unwrap().info;
    assert!(info.height < 1800, "{} x {}", info.width, info.height);
}

#[test]
fn a_heif_is_read_without_its_pictures_or_says_why_it_cannot_be_opened() {
    use craft_heif::testdata::{Prop, Spec, build};
    let photo = |x: u32, y: u32| [((x * 7 + y * 13) % 200 + 30) as u16, ((x * y) % 200) as u16, 150];
    let bytes = build(&Spec { props: vec![Prop::Irot(1)], exif: Some(exif_block()), ..Spec::new(1024, 768, &photo) });
    if lightcraft_codecs::Format::Heif.can_decode() {
        assert_same("a.heic", &bytes, 25);
    } else {
        let mut file = counted(&bytes);
        let Err(HeaderError::Unsupported(why)) = probe_header("a.heic", &mut file) else { panic!("opened without a decoder") };
        assert!(why.contains("isn't included"), "{why}");
        assert!(file.read * 4 < bytes.len() as u64, "a file nothing can open is not read whole");
    }
}

#[test]
fn metadata_among_the_pixels_is_still_found() {
    // the XMP packet's bytes lie inside the strip: leaving the strip out would lose the rating
    let mut bytes = scan(1400, 1200);
    let order = ByteOrder::Little;
    let tiff = craft_tiff::Tiff::parse(&bytes).unwrap();
    let strip = tiff.ifds[0].u64(t::STRIP_OFFSETS).unwrap() as usize + (1 << 20);
    let table = order.read_u32(&bytes, 4).unwrap() as usize;
    let entries = order.read_u16(&bytes, table).unwrap() as usize;
    let xmp = (0..entries).map(|i| table + 2 + i * 12).find(|&e| order.read_u16(&bytes, e) == Some(700)).unwrap();
    bytes[strip..strip + XMP.len()].copy_from_slice(XMP.as_bytes());
    bytes[xmp + 8..xmp + 12].copy_from_slice(&(strip as u32).to_le_bytes());
    let part = probe_header("a.tif", &mut counted(&bytes)).unwrap();
    assert_eq!(part.info.xmp, probe_bytes("a.tif", &bytes).unwrap().xmp);
    assert!(part.info.xmp.is_some());
}

#[test]
fn a_file_cut_short_is_refused_in_part_as_it_is_whole() {
    let bytes = jpeg(1600, 1200);
    let cut = &bytes[..bytes.len() - 5000];
    assert!(probe_bytes("a.jpg", cut).is_err());
    assert!(matches!(probe_header("a.jpg", &mut counted(cut)), Err(HeaderError::Refused(_))));
    assert!(matches!(probe_header("a.jpg", &mut counted(&[])), Err(HeaderError::Refused(_))));
}

#[test]
fn damaged_files_never_stop_a_probe() {
    // every kind of file, with its tables shot through and cut anywhere: an answer or a refusal, never a panic
    for (name, bytes) in [
        ("a.jpg", jpeg(1000, 700)),
        ("a.nef", raw("NIKON CORPORATION", "NIKON Z 6", 1200, 400)),
        ("a.psd", psd(1 << 20)),
        ("a.heic", craft_heif::testdata::build(&craft_heif::testdata::Spec::new(640, 480, &|x, y| [(x ^ y) as u16 & 255, 9, 9]))),
    ] {
        for seed in 0..60usize {
            let mut b = bytes.clone();
            for k in 0..6 {
                let at = (seed * 7919 + k * 104_729) % 3000;
                b[at] = b[at].wrapping_add((seed * 31 + k * 17 + 1) as u8);
            }
            b.truncate(b.len() - (seed % 5) * 60_000);
            let part = probe_header(name, &mut counted(&b));
            if let (Ok(part), Ok(whole)) = (part, probe_bytes(name, &b)) {
                assert_eq!((part.info.width, part.info.height), (whole.width, whole.height), "{name} {seed}");
            }
        }
    }
}

#[test]
fn the_quick_hash_tells_files_apart_by_size_and_both_ends() {
    let long = noise(400_000);
    let hash = |b: &[u8]| quick_hash(b.len() as u64, b, &b[b.len().saturating_sub(65536)..]);
    let change = |at: usize| {
        let mut b = long.clone();
        b[at] ^= 1;
        hash(&b)
    };
    assert_eq!(hash(&long).len(), 64);
    assert_ne!(hash(&long), change(10));
    assert_ne!(hash(&long), change(long.len() - 10));
    assert_ne!(hash(&long), hash(&long[..long.len() - 1]));
    // a short file is hashed whole
    let short = &long[..100_000];
    let mut other = short.to_vec();
    other[50_000] ^= 1;
    assert_ne!(hash(short), hash(&other));
}

/// Quick hashes are kept in libraries for ever: SHA-256 of the size (big-endian, 64 bits) and the first and last 64 KiB, as
/// any other program computes it.
#[test]
fn a_quick_hash_is_the_same_everywhere() {
    let long: Vec<u8> = (0..200_000u32).map(|i| (i * 7 + (i >> 8)) as u8).collect();
    assert_eq!(quick_hash_of(&long), "b759a2ef61323caa9084890cdbdabca2f8a2fcbf40a30cc2567db1d307afb6df");
    assert_eq!(quick_hash_of(b"abc"), "c3494ca1a2cf8eeb8a11ded316fb55b83c3bbbedb6313cd50415251e5d09e12f");
}

/// Every raw of the corpus described from its headers is what the whole file says it is.
#[test]
fn camera_files_read_in_part_say_what_the_whole_file_says() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/raw");
    let files = crate::walk::files_in(&root, None, crate::walk::Limits::default(), |_| true).files;
    if files.is_empty() {
        lightcraft_testkit::skip!(Corpus, "no corpus/raw folder");
        return;
    }
    let mut partial = 0;
    let mut whole_reads = 0;
    let mut refused = 0;
    for path in files {
        let (name, bytes) = (path.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&path).unwrap());
        match (probe_header(&name, &mut counted(&bytes)), probe_bytes(&name, &bytes)) {
            (Ok(part), Ok(mut whole)) => {
                // A documented full-read fallback retains the full content checksum;
                // a partial probe deliberately cannot supply it. Compare all other
                // metadata and the quick checksum in either case.
                if part.info.content_hash.is_none() {
                    whole.content_hash = None;
                    partial += 1;
                } else {
                    whole_reads += 1;
                }
                assert_eq!(format!("{:?}", part.info), format!("{:?}", whole), "{name}");
                eprintln!("{name}: read {} of {} bytes", part.read, bytes.len());
            }
            (Err(_), Err(_)) => {
                refused += 1;
            }
            (part, whole) => panic!("{name}: {:?} in part, {:?} whole", part.err(), whole.err()),
        }
    }
    eprintln!("camera corpus: {partial} partial probes, {whole_reads} full reads, {refused} matched refusals");
    assert!(partial > 0, "the real corpus exercised no successful partial header reads");
}
