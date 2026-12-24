use serde::{Deserialize, Serialize};

/// A rectangle in fractions of the picture: 0..1, origin at the top left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub const WHOLE: Self = Self { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 };

    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub fn width(&self) -> f32 {
        (self.x1 - self.x0).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.y1 - self.y0).max(0.0)
    }

    pub fn area(&self) -> f32 {
        self.width() * self.height()
    }

    pub fn center(&self) -> (f32, f32) {
        ((self.x0 + self.x1) / 2.0, (self.y0 + self.y1) / 2.0)
    }

    pub fn moved(&self, dx: f32, dy: f32) -> Self {
        Self { x0: self.x0 + dx, y0: self.y0 + dy, x1: self.x1 + dx, y1: self.y1 + dy }
    }

    /// The part inside the picture; `None` for an empty rectangle or numbers that are not numbers.
    pub(crate) fn clipped(&self) -> Option<Self> {
        let finite = [self.x0, self.y0, self.x1, self.y1].iter().all(|v| v.is_finite());
        let r = Self { x0: self.x0.max(0.0), y0: self.y0.max(0.0), x1: self.x1.min(1.0), y1: self.y1.min(1.0) };
        (finite && r.x1 > r.x0 && r.y1 > r.y0).then_some(r)
    }

    /// The smallest rectangle with the same centre that is at least `w` by `h`.
    pub(crate) fn at_least(&self, w: f32, h: f32) -> Self {
        let (cx, cy) = self.center();
        let (w, h) = (self.width().max(w) / 2.0, self.height().max(h) / 2.0);
        Self { x0: cx - w, y0: cy - h, x1: cx + w, y1: cy + h }
    }
}

/// A face as the detector gave it. Boxes it is not sure of are better left out: every face here counts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FaceIn {
    pub rect: Rect,
    /// Eye on the left of the picture, eye on the right, nose tip, mouth corner on the left, mouth corner on the right,
    /// in fractions of the picture. Without them only the light and the sharpness of the whole face can be read.
    pub landmarks: Option<[(f32, f32); 5]>,
    /// Who it is, when known: a person or a group of look-alike faces. Only ever compared for equality.
    pub who: Option<u64>,
}

/// Where the pixels came from. Only frames with the same source are compared: cameras sharpen their own previews.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    #[default]
    Unknown,
    /// The camera's preview inside a raw.
    Preview,
    /// The photo is itself a JPEG, HEIF, TIFF...
    File,
    /// Developed from the raw here.
    Render,
}

/// What the camera wrote down about the exposure, as far as the caller trusts it. Used to hold a claim back, never to make one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct About {
    pub source: Source,
    /// Exposure compensation or bracket step, in thirds of a stop. Frames whose steps differ are never called too dark or too bright.
    pub bias_thirds: Option<i8>,
    /// Shutter time in seconds.
    pub shutter: Option<f32>,
    /// Focal length in 35 mm terms.
    pub focal: Option<f32>,
}

/// An upright sRGB picture, about 2048 px on its long edge, and what is known about it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Input<'a> {
    /// `width * height * 3` bytes, rows from the top.
    pub rgb: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub faces: &'a [FaceIn],
    /// Where the camera focused, when it says.
    pub focus_point: Option<Rect>,
    pub about: About,
}
