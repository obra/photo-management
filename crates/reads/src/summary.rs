use crate::face::{Face, Pose};
use crate::input::{Rect, Source};
use serde::{Deserialize, Serialize};

/// Version of comparable measurements and record layout. Raise when these change.
/// The formerly unused v2 noise byte is now optional diagnostic evidence only;
/// zero in an older v2 record remains unavailable and does not invalidate it.
pub const VERSION: u16 = 2;

/// Cells of the coarse grid of detail kept for later, across and down.
pub(crate) const GRID: (usize, usize) = (6, 4);
const NONE: u8 = 0;
const NO_BIAS: i8 = i8::MIN;
/// Most faces kept for one photo.
pub(crate) const MAX_FACES: usize = 255;

/// What is kept about a photo when the pixels are gone: 92 bytes, and 18 for each face.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub(crate) version: u16,
    pub(crate) source: Source,
    pub(crate) bias: i8,
    pub(crate) size: [u16; 2],
    /// 0 for none.
    pub(crate) look: u64,
    /// Optional quiet-tenth high-frequency response proxy, 0=unavailable;
    /// codes 1..255 pack sqrt(0..0.25 of upright rendered luma white); code 1
    /// is quantized zero, not proof of no noise. Not used for ranking.
    pub(crate) noise: u8,
    /// Brightness: the middle of the picture's, of its brightest tenth, and of the subject's.
    pub(crate) middle: u8,
    pub(crate) bright: u8,
    pub(crate) subject: u8,
    /// Shares lost: all blown, the largest area blown or nearly so, and all black; then blown and black where the camera focused.
    pub(crate) blown: u8,
    pub(crate) blown_area: u8,
    pub(crate) nearly_blown_area: u8,
    pub(crate) black: u8,
    pub(crate) subject_blown: u8,
    pub(crate) subject_black: u8,
    /// Share that is more than a dark grey.
    pub(crate) lit: u8,
    /// Detail of the sharpest tenth of the picture, and at the camera's focus point.
    pub(crate) detail: u8,
    pub(crate) focus_detail: u8,
    pub(crate) grid: [u8; GRID.0 * GRID.1],
    /// Coarse luminance for confirming similar scenes even if a fine fingerprint changes from blur.
    pub(crate) luminance: [u8; GRID.0 * GRID.1 / 2],
    /// Small local detail bands, two bits per cell. Zero means not measured.
    pub(crate) local: [u8; GRID.0 * GRID.1],
    pub(crate) faces: Vec<FaceSummary>,
}

/// What is kept about one face.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaceSummary {
    pub(crate) rect: [u16; 4],
    /// Distance between the eyes, in 65535ths of the long edge; 0 without landmarks.
    pub(crate) eyes_apart: u16,
    pub(crate) yaw: i8,
    pub(crate) pitch: i8,
    pub(crate) level: u8,
    pub(crate) blown: u8,
    pub(crate) detail: u8,
    pub(crate) open: [u8; 2],
    pub(crate) mouth: u8,
}

/// Detail and other logarithms in steps of 0.02 from -1.5, 0 for none.
pub(crate) fn pack(v: Option<f32>) -> u8 {
    v.filter(|v| v.is_finite()).map_or(NONE, |v| ((v + 1.5) / 0.02 + 1.0).round().clamp(1.0, 255.0) as u8)
}

pub(crate) fn unpack(v: u8) -> Option<f32> {
    (v != NONE).then(|| (f32::from(v) - 1.0) * 0.02 - 1.5)
}

/// 0..`top` in 254 steps, 0 for none.
fn pack_to(v: Option<f32>, top: f32) -> u8 {
    v.filter(|v| v.is_finite()).map_or(NONE, |v| (v / top * 254.0 + 1.0).round().clamp(1.0, 255.0) as u8)
}

fn unpack_to(v: u8, top: f32) -> Option<f32> {
    (v != NONE).then(|| (f32::from(v) - 1.0) / 254.0 * top)
}

/// A share of 0..1, finer near 0 where it matters.
pub(crate) fn pack_share(v: f32) -> u8 {
    (v.clamp(0.0, 1.0).sqrt() * 255.0).round() as u8
}

pub(crate) fn unpack_share(v: u8) -> f32 {
    (f32::from(v) / 255.0).powi(2)
}

pub(crate) fn pack_level(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub(crate) fn unpack_level(v: u8) -> f32 {
    f32::from(v) / 255.0
}

const MOST_OPEN: f32 = 4.0;
const WIDEST_MOUTH: f32 = 3.0;
const NO_TURN: i8 = i8::MIN;

impl FaceSummary {
    pub(crate) fn of(face: &Face, noise: f32, long: f32) -> Self {
        let to = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
        let turn = |v: Option<f32>| v.map_or(NO_TURN, |v| v.round().clamp(-90.0, 90.0) as i8);
        Self {
            rect: [to(face.rect.x0), to(face.rect.y0), to(face.rect.x1), to(face.rect.y1)],
            eyes_apart: face.eyes_apart.map_or(0, |v| to(v / long).max(1)),
            yaw: turn(face.pose.map(|p| p.yaw)),
            pitch: turn(face.pose.map(|p| p.pitch)),
            level: pack_level(face.level),
            blown: pack_share(face.blown),
            detail: pack(face.detail(noise)),
            open: face.open.map(|v| pack_to(v, MOST_OPEN)),
            mouth: pack_to(face.mouth, WIDEST_MOUTH),
        }
    }

    pub fn rect(&self) -> Rect {
        let [x0, y0, x1, y1] = self.rect.map(|v| f32::from(v) / 65535.0);
        Rect { x0, y0, x1, y1 }
    }

    /// Distance between the eyes as a share of the photo's long edge.
    pub(crate) fn eyes_apart(&self) -> Option<f32> {
        (self.eyes_apart > 0).then(|| f32::from(self.eyes_apart) / 65535.0)
    }

    pub(crate) fn pose(&self) -> Option<Pose> {
        (self.yaw != NO_TURN && self.pitch != NO_TURN).then(|| Pose { yaw: f32::from(self.yaw), pitch: f32::from(self.pitch) })
    }

    pub(crate) fn open(&self) -> [Option<f32>; 2] {
        self.open.map(|v| unpack_to(v, MOST_OPEN))
    }

    pub(crate) fn mouth(&self) -> Option<f32> {
        unpack_to(self.mouth, WIDEST_MOUTH)
    }

    fn write(&self, out: &mut Vec<u8>) {
        for v in self.rect.iter().chain([&self.eyes_apart]) {
            out.extend(v.to_le_bytes());
        }
        out.extend([self.yaw as u8, self.pitch as u8, self.level, self.blown, self.detail, self.open[0], self.open[1], self.mouth]);
    }

    fn read(r: &mut Reader) -> Option<Self> {
        Some(Self {
            rect: [r.u16()?, r.u16()?, r.u16()?, r.u16()?],
            eyes_apart: r.u16()?,
            yaw: r.u8()? as i8,
            pitch: r.u8()? as i8,
            level: r.u8()?,
            blown: r.u8()?,
            detail: r.u8()?,
            open: [r.u8()?, r.u8()?],
            mouth: r.u8()?,
        })
    }
}

/// A record that ends too early or does not add up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damaged;

impl std::fmt::Display for Damaged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the stored read is damaged")
    }
}

impl std::error::Error for Damaged {}

impl Summary {
    /// Whether the numbers were made by the code that is running, so that they can be compared.
    pub fn is_current(&self) -> bool {
        self.version == VERSION
    }

    /// The fingerprint for look-alikes ([`crate::LOOK_ALIKE`]); `None` for a picture with nothing in it.
    pub fn look(&self) -> Option<u64> {
        (self.look != 0).then_some(self.look)
    }

    pub fn faces(&self) -> &[FaceSummary] {
        &self.faces
    }

    /// Source actually measured, not a catalog or preview placement inference.
    pub fn source(&self) -> Source {
        self.source
    }

    /// Width and height of the picture that was measured.
    pub fn size(&self) -> (u16, u16) {
        (self.size[0], self.size[1])
    }

    /// Whether there was no picture to measure: too small, or fewer bytes than its size says.
    pub(crate) fn is_empty(&self) -> bool {
        self.bright == 0 && self.black == 0
    }

    pub(crate) fn bias(&self) -> Option<i8> {
        (self.bias != NO_BIAS).then_some(self.bias)
    }

    pub(crate) fn set_bias(&mut self, bias: Option<i8>) {
        self.bias = bias.map_or(NO_BIAS, |b| b.max(NO_BIAS + 1));
    }

    /// Quiet-tenth high-frequency response in upright rendered 8-bit sRGB luma,
    /// normalized by white. Texture and resampling can also raise it.
    /// Neither a mathematical lower bound nor a calibrated sensor-noise score.
    pub fn noise_proxy(&self) -> Option<f32> {
        unpack_to(self.noise, 0.5).map(|v| v * v)
    }

    pub(crate) fn set_noise_proxy(&mut self, value: Option<f32>) {
        self.noise = pack_to(value.filter(|v| (0.0..=0.25).contains(v)).map(f32::sqrt), 0.5);
    }

    pub fn detail(&self) -> Option<f32> {
        unpack(self.detail)
    }

    /// Focus detail at the recorded focus point, if measured.
    pub fn subject_detail(&self) -> Option<f32> {
        unpack(self.focus_detail)
    }
    /// Median brightness of the measured frame.
    pub fn brightness(&self) -> Option<f32> {
        (!self.is_empty()).then(|| unpack_level(self.middle))
    }
    /// Share of unblown pixels; not a prediction of artistic quality.
    pub fn retained_highlights(&self) -> Option<f32> {
        (!self.is_empty()).then(|| 1.0 - unpack_share(self.blown))
    }

    /// Appends the record: version, length, fields; numbers are little-endian.
    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend(self.version.to_le_bytes());
        let at = out.len();
        out.extend([0, 0]);
        out.extend([self.source as u8, self.bias as u8]);
        out.extend(self.size[0].to_le_bytes());
        out.extend(self.size[1].to_le_bytes());
        out.extend(self.look.to_le_bytes());
        out.extend(self.singles());
        out.extend(self.grid);
        out.extend(self.luminance);
        out.extend(self.local);
        let faces = &self.faces[..self.faces.len().min(MAX_FACES)];
        out.push(faces.len() as u8);
        for face in faces {
            face.write(out);
        }
        let length = (out.len() - at - 2) as u16;
        out[at..at + 2].copy_from_slice(&length.to_le_bytes());
    }

    fn singles(&self) -> [u8; 13] {
        [
            self.noise,
            self.middle,
            self.bright,
            self.subject,
            self.blown,
            self.blown_area,
            self.nearly_blown_area,
            self.black,
            self.subject_blown,
            self.subject_black,
            self.lit,
            self.detail,
            self.focus_detail,
        ]
    }

    /// Takes one record off the front of `bytes`. `Ok(None)` is a record of another version: skipped, to be measured again.
    pub fn read(bytes: &mut &[u8]) -> Result<Option<Self>, Damaged> {
        let mut head = Reader(bytes);
        let (version, length) = (head.u16().ok_or(Damaged)?, usize::from(head.u16().ok_or(Damaged)?));
        let (body, rest) = head.0.split_at_checked(length).ok_or(Damaged)?;
        *bytes = rest;
        if version != VERSION {
            return Ok(None);
        }
        let mut r = Reader(body);
        let out = Self::body(&mut r).ok_or(Damaged)?;
        if r.0.is_empty() { Ok(Some(out)) } else { Err(Damaged) }
    }

    fn body(r: &mut Reader) -> Option<Self> {
        let source = match r.u8()? {
            0 => Source::Unknown,
            1 => Source::Preview,
            2 => Source::File,
            3 => Source::Render,
            _ => return None,
        };
        let bias = r.u8()? as i8;
        let size = [r.u16()?, r.u16()?];
        let look = r.u64()?;
        let [noise, middle, bright, subject, blown, blown_area, nearly_blown_area, black, subject_blown, subject_black, lit, detail, focus_detail] =
            r.take()?;
        let grid = r.take()?;
        let luminance = r.take()?;
        let local = r.take()?;
        let count = r.u8()?;
        let faces = (0..count).map(|_| FaceSummary::read(r)).collect::<Option<Vec<_>>>()?;
        Some(Self {
            version: VERSION,
            source,
            bias,
            size,
            look,
            noise,
            middle,
            bright,
            subject,
            blown,
            blown_area,
            nearly_blown_area,
            black,
            subject_blown,
            subject_black,
            lit,
            detail,
            focus_detail,
            grid,
            luminance,
            local,
            faces,
        })
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take().map(|[v]| v)
    }

    fn u16(&mut self) -> Option<u16> {
        self.take().map(u16::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.take().map(u64::from_le_bytes)
    }
}
