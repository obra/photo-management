//! How a photo was taken, as numbers: what the pairs, the stops and a search ask of every photo.

use lightcraft_meta::RegionKind;

use super::put;
use crate::{CaptureProvenance, MediaKind, Photo, StopHint};

/// No number: the photo doesn't say.
pub(crate) const NONE: u32 = u32::MAX;
/// A complete recorded offset only has whole minutes in RFC3339; this is not one.
const NO_OFFSET: i16 = i16::MIN;

/// What [`Facts::bits`] says.
pub(crate) mod bit {
    /// The exposure bias in thirds of a stop, as an `i8`, when [`BIASED`] is set.
    pub(crate) const BIAS: u32 = 0xFF;
    pub(crate) const BIASED: u32 = 1 << 8;
    /// The person said a stack starts here, or that the photo belongs to the one before.
    pub(crate) const BREAK: u32 = 1 << 9;
    pub(crate) const JOIN: u32 = 1 << 10;
    /// Has a place on the map.
    pub(crate) const GPS: u32 = 1 << 11;
    /// Has a face, named or not.
    pub(crate) const FACES: u32 = 1 << 12;
    /// Displayed date is a known filesystem fallback, not camera time.
    pub(crate) const CLOCK_UNTRUSTED: u32 = 1 << 13;
    /// Valid recorded local capture time includes an explicit fractional second (including .000).
    pub(crate) const KNOWN_SUBSECOND: u32 = 1 << 14;
    /// Recorded, syntactically valid capture time through the second.
    pub(crate) const RECORDED_TIME: u32 = 1 << 15;
    /// [`super::shape`], from here up.
    pub(crate) const SHAPE_AT: u32 = 16;
}

/// The numbers of one photo. Of the fractions, the bits of the `f32`; [`NONE`] is a NaN.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Facts {
    pub(crate) bits: u32,
    pub(crate) iso: u32,
    pub(crate) aperture: u32,
    pub(crate) focal: u32,
    pub(crate) shutter: u32,
    /// The import that brought it in.
    pub(crate) ingest: u32,
    /// Recorded UTC offset in minutes, or NO_OFFSET.
    recorded_offset_minutes: i16,
}

impl Facts {
    pub(crate) const NONE: Facts =
        Facts { bits: 0, iso: NONE, aperture: NONE, focal: NONE, shutter: NONE, ingest: NONE, recorded_offset_minutes: NO_OFFSET };

    pub(crate) fn of(p: &Photo) -> Facts {
        let m = &p.meta;
        let number = |v: Option<f32>| v.filter(|v| !v.is_nan()).map_or(NONE, f32::to_bits);
        // (a camera steps in thirds or halves; a half is told from its neighbours, which is all that is asked)
        let bias = m.exposure_bias.filter(|b| b.is_finite()).map(|b| (b * 3.0).round() as i8);
        let recorded_time = p.capture_provenance == CaptureProvenance::RecordedMetadata
            && p.captured.as_deref().is_some_and(|iso| {
                super::plain_time(iso) == Some(19) && crate::dates::ends_as_a_time_does(iso) && lightcraft_meta::DateTime::parse_iso(iso).is_some()
            });
        let known_subsecond = recorded_time
            && p.captured
                .as_deref()
                .is_some_and(|iso| iso.as_bytes().get(19) == Some(&b'.') && iso.as_bytes().get(20).is_some_and(u8::is_ascii_digit));
        let marks = [
            (bias.is_some(), bit::BIASED),
            (p.stop_hint == StopHint::Break, bit::BREAK),
            (p.stop_hint == StopHint::Join, bit::JOIN),
            (crate::rules::valid_gps(m.gps).is_some(), bit::GPS),
            (m.regions.iter().any(|r| r.kind == RegionKind::Face), bit::FACES),
            (p.capture_provenance.clock_untrusted(), bit::CLOCK_UNTRUSTED),
            (known_subsecond, bit::KNOWN_SUBSECOND),
            (recorded_time, bit::RECORDED_TIME),
        ];
        let bits = marks.into_iter().filter(|(on, _)| *on).fold(0, |all, (_, b)| all | b);
        Facts {
            bits: bits | u32::from(bias.unwrap_or(0) as u8) | shape(p.width, p.height) << bit::SHAPE_AT,
            iso: m.iso.unwrap_or(NONE),
            aperture: number(m.aperture),
            focal: number(m.focal_mm),
            shutter: number(m.shutter_seconds().map(|s| s as f32)),
            ingest: p.ingest.unwrap_or(NONE),
            recorded_offset_minutes: p.recorded_capture_offset_seconds().and_then(|seconds| i16::try_from(seconds / 60).ok()).unwrap_or(NO_OFFSET),
        }
    }
}

/// A frame's long edge in hundredths of its short one, however it is turned; 0 when a size isn't known.
pub(crate) fn shape(width: u32, height: u32) -> u32 {
    let (long, short) = (width.max(height), width.min(height));
    if short == 0 {
        return 0;
    }
    u32::try_from((u64::from(long) * 100 + u64::from(short) / 2) / u64::from(short)).unwrap_or(u32::MAX).min(0xFFFF)
}

/// Whether a file of this format can be what a camera writes beside its raw.
pub(crate) fn is_picture(format: &str) -> bool {
    ["jpeg", "jpg", "heic", "heif", "hif"].iter().any(|f| format.eq_ignore_ascii_case(f))
}

/// What a camera's own number begins with in [`body`], and its make and model.
pub(crate) const SERIAL: char = '#';
const MODEL: char = '=';
/// What films is never the camera that takes photos, so that a film is in no stack with them.
const FILM: char = '>';

/// Which camera took `p`, added to `out`: its serial number, or its make and model where the file has none (some write
/// only zeros).
pub(crate) fn body(p: &Photo, out: &mut String) {
    if p.kind == MediaKind::Video {
        out.push(FILM);
    }
    let serial = p.meta.serial_number.trim();
    if serial.chars().any(|c| c != '0') {
        out.push(SERIAL);
        super::push_lowercase(out, serial);
        return;
    }
    out.push(MODEL);
    super::push_lowercase(out, p.meta.make.trim());
    out.push(' ');
    super::push_lowercase(out, p.meta.camera.trim());
}

/// [`Facts`], a column each.
#[derive(Clone, Default)]
pub(crate) struct Columns {
    pub(crate) bits: Vec<u32>,
    pub(crate) iso: Vec<u32>,
    pub(crate) aperture: Vec<u32>,
    pub(crate) focal: Vec<u32>,
    pub(crate) shutter: Vec<u32>,
    pub(crate) ingest: Vec<u32>,
    recorded_offset_minutes: Vec<i16>,
}

impl Columns {
    pub(crate) fn with_capacity(n: usize) -> Columns {
        let column = || Vec::with_capacity(n);
        Columns {
            bits: column(),
            iso: column(),
            aperture: column(),
            focal: column(),
            shutter: column(),
            ingest: column(),
            recorded_offset_minutes: Vec::with_capacity(n),
        }
    }

    pub(crate) fn at(&self, i: usize) -> Option<Facts> {
        Some(Facts {
            bits: *self.bits.get(i)?,
            iso: *self.iso.get(i)?,
            aperture: *self.aperture.get(i)?,
            focal: *self.focal.get(i)?,
            shutter: *self.shutter.get(i)?,
            ingest: *self.ingest.get(i)?,
            recorded_offset_minutes: *self.recorded_offset_minutes.get(i)?,
        })
    }

    pub(crate) fn recorded_offset_seconds(&self, i: usize) -> Option<i32> {
        let minutes = *self.recorded_offset_minutes.get(i)?;
        (minutes != NO_OFFSET).then_some(i32::from(minutes) * 60)
    }

    pub(crate) fn set(&mut self, i: usize, f: Facts) {
        put(&mut self.bits, i, f.bits);
        put(&mut self.iso, i, f.iso);
        put(&mut self.aperture, i, f.aperture);
        put(&mut self.focal, i, f.focal);
        put(&mut self.shutter, i, f.shutter);
        put(&mut self.ingest, i, f.ingest);
        put(&mut self.recorded_offset_minutes, i, f.recorded_offset_minutes);
    }

    pub(crate) fn push(&mut self, f: Facts) {
        self.bits.push(f.bits);
        self.iso.push(f.iso);
        self.aperture.push(f.aperture);
        self.focal.push(f.focal);
        self.shutter.push(f.shutter);
        self.ingest.push(f.ingest);
        self.recorded_offset_minutes.push(f.recorded_offset_minutes);
    }
}
