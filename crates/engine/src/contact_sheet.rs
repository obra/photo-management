//! Paginated contact sheets, rendered with the normal export pipeline and packaged as PDF
//! ([`crate::pdf`]).
#[cfg(test)]
use crate::export::{Anchor, Watermark, draw_watermark};
use crate::export::{ExportFormat, ExportOptions, encode_image};
use crate::{Session, media::RenderJob};
use lightcraft_pipeline::{OutputDepth, OutputSpace};
use lightcraft_raster::Rgba8;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub paper: String,
    pub landscape: bool,
    pub columns: usize,
    pub rows: usize,
    pub captions: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { paper: "a4".into(), landscape: false, columns: 3, rows: 4, captions: true }
    }
}

impl Options {
    pub fn parse(p: &Value) -> Result<Self, String> {
        let mut settings = p.as_object().cloned().ok_or("params must be an object")?;
        settings.remove("path");
        settings.remove("ids");
        settings.remove("id");
        let o: Self = serde_json::from_value(Value::Object(settings)).map_err(|e| e.to_string())?;
        o.layout()?;
        Ok(o)
    }

    fn layout(&self) -> Result<Layout, String> {
        if !(1..=8).contains(&self.columns) || !(1..=10).contains(&self.rows) {
            return Err("columns must be 1–8 and rows 1–10".into());
        }
        let (mut w, mut h) = match self.paper.as_str() {
            "a4" => (595.28, 841.89),
            "letter" => (612.0, 792.0),
            _ => return Err("paper must be a4 or letter".into()),
        };
        if self.landscape {
            std::mem::swap(&mut w, &mut h);
        }
        // Fixed 150 dpi, bounded paper sizes and grid dimensions keep allocations predictable.
        let width = (w * 150.0 / 72.0_f64).round() as usize;
        let height = (h * 150.0 / 72.0_f64).round() as usize;
        Ok(Layout { points: (w, h), width, height, cell_w: (width - 120) / self.columns, cell_h: (height - 120) / self.rows })
    }
}

struct Layout {
    points: (f64, f64),
    width: usize,
    height: usize,
    cell_w: usize,
    cell_h: usize,
}

pub struct Prepared {
    options: Options,
    items: Vec<(String, RenderJob)>,
}

pub struct Document {
    pub bytes: Vec<u8>,
    pub pages: usize,
    pub photos: usize,
}

pub fn prepare(session: &mut Session, p: &Value) -> Result<Prepared, String> {
    let options = Options::parse(p)?;
    if let Some(ids) = p.get("ids") {
        let a = ids.as_array().ok_or("ids must be an array of photo ids")?;
        if a.iter().any(|v| v.as_u64().is_none()) {
            return Err("ids must contain only photo ids".into());
        }
    }
    if p.get("id").is_some_and(|v| v.as_u64().is_none()) {
        return Err("id must be a photo id".into());
    }
    let ids = session.targets(p).map_err(|e| e.to_string())?;
    if ids.is_empty() || ids.len() > 1000 {
        return Err("select between 1 and 1000 photos".into());
    }
    let l = options.layout()?;
    if ids.len().div_ceil(options.columns * options.rows) > 100 {
        return Err("contact sheets are limited to 100 pages; increase the grid size or select fewer photos".into());
    }
    let mut items = Vec::with_capacity(ids.len());
    for id in ids {
        let name = session.catalog.photo(id).ok_or("no such photo")?.file_name.clone();
        let job = session.export_job(id, l.cell_w - 16, l.cell_h - 48, OutputSpace::Srgb, OutputDepth::U8)?;
        items.push((name, job));
    }
    Ok(Prepared { options, items })
}

impl Prepared {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Cancellation produces no partial document; callers write only after this succeeds.
    pub fn run(self, progress: &mut dyn FnMut(usize, &str) -> bool) -> Result<Document, String> {
        let l = self.options.layout()?;
        let capacity = self.options.columns * self.options.rows;
        let photos = self.items.len();
        let pages = photos.div_ceil(capacity);
        let mut pdf = crate::pdf::Pdf::new(Vec::new())?;
        let mut page = Rgba8::filled(l.width, l.height, [255; 4]);
        for (i, (name, job)) in self.items.into_iter().enumerate() {
            if !progress(i, &name) {
                return Err("Contact sheet cancelled".into());
            }
            let image = job.run().rendered?.image;
            let slot = i % capacity;
            let x = 60 + slot % self.options.columns * l.cell_w;
            let y = 60 + slot / self.options.columns * l.cell_h;
            // The renderer fits within the requested rectangle and applies crop/orientation.
            if image.width > l.cell_w - 16 || image.height > l.cell_h - 48 {
                return Err("render exceeded contact sheet cell".into());
            }
            blit(&mut page, &image, x + (l.cell_w - image.width) / 2, y + (l.cell_h - 40 - image.height) / 2)?;
            if self.options.captions {
                let mut caption = Rgba8::filled(l.cell_w - 16, 28, [255; 4]);
                draw_caption(&mut caption, &name, i + 1, photos);
                blit(&mut page, &caption, x + 8, y + l.cell_h - 36)?;
            }
            if slot + 1 == capacity || i + 1 == photos {
                let jpg = encode_image(&page, &ExportOptions { format: ExportFormat::Jpeg, quality: 92, ..Default::default() })?;
                if pdf.len().saturating_add(jpg.len()) > 256 * 1024 * 1024 {
                    return Err("contact sheet exceeds 256 MiB; select fewer photos".into());
                }
                pdf.image_page(&jpg, l.width, l.height, l.points, "")?;
                page.data.fill([255; 4]);
            }
        }
        if !progress(photos, "PDF") {
            return Err("Contact sheet cancelled".into());
        }
        Ok(Document { bytes: pdf.finish("")?, pages, photos })
    }
}

const CAPTION_PX: f32 = 14.0;
const CAPTION_GAP: f32 = 8.0;
const CAPTION_PAD: f32 = 2.0;

fn clean_caption(name: &str) -> String {
    name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

fn middle_ellipsis(cells: &[&str], limit: usize) -> String {
    if cells.len() <= limit {
        return cells.concat();
    }
    let left = limit / 2;
    let right = limit - left - 1;
    format!("{}…{}", cells.iter().take(left).copied().collect::<String>(), cells.iter().skip(cells.len() - right).copied().collect::<String>())
}

#[cfg(test)]
fn caption_text(name: &str, width: usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    let clean = clean_caption(name);
    let cells: Vec<_> = clean.graphemes(true).collect();
    middle_ellipsis(&cells, (width / 14).max(3))
}

/// Document-local one-based position, not a catalog ID. Never resets at a page boundary.
fn caption_ordinal(number: usize, photos: usize) -> String {
    let digits = photos.to_string().len().max(2);
    format!("{number:0digits$}")
}

fn text_layout(text: &str, width: f32) -> Option<crate::text::TextLayout> {
    let text = text.trim();
    // The shared renderer truncates at MAX_CHARS; never let it cut our retained grapheme.
    if text.chars().take(crate::text::MAX_CHARS + 1).count() > crate::text::MAX_CHARS {
        return None;
    }
    crate::text::TextLayout::new(text, CAPTION_PX, false, crate::fonts::CRAFT_FONTS).filter(|layout| layout.width > 0.0 && layout.width <= width)
}

/// Prefer a complete name, then search a bounded middle-ellipsis budget using actual font metrics.
/// Every accepted candidate fits; unsupported or enormous graphemes can fall back to the ordinal.
fn fitted_caption_name(name: &str, width: f32) -> Option<crate::text::TextLayout> {
    use unicode_segmentation::UnicodeSegmentation;
    let clean = clean_caption(name);
    if let Some(layout) = text_layout(&clean, width) {
        return Some(layout);
    }
    let cells: Vec<_> = clean.trim().graphemes(true).collect();
    let mut lo = 3;
    let mut hi = cells.len().saturating_sub(1).min(crate::text::MAX_CHARS);
    let mut best = None;
    while lo <= hi {
        let limit = lo + (hi - lo) / 2;
        let text = middle_ellipsis(&cells, limit);
        if let Some(layout) = text_layout(&text, width) {
            best = Some(layout);
            lo = limit + 1;
        } else {
            hi = limit - 1;
        }
    }
    best
}

fn paint_caption_text(caption: &mut Rgba8, layout: &crate::text::TextLayout, x: f32, from: usize, to: usize) {
    let (w, h) = (caption.width, caption.height);
    let y = (h as f32 - layout.height) / 2.0;
    layout.draw_in(x, y, w as f32, h as f32, |gx, gy, coverage| {
        let (Ok(gx), Ok(gy)) = (usize::try_from(gx), usize::try_from(gy)) else { return };
        if gx >= w || gy >= h || gx < from || gx >= to {
            return;
        }
        for channel in &mut caption.data[gy * w + gx][..3] {
            *channel = (f32::from(*channel) + (32.0 - f32::from(*channel)) * coverage.clamp(0.0, 1.0)).round() as u8;
        }
    });
}

/// One centred, single-line caption. Its independent number remains legible even when two
/// filenames are identical, ellipsized, or rendered as the same fallback glyphs.
fn draw_caption(caption: &mut Rgba8, name: &str, number: usize, photos: usize) {
    let width = caption.width;
    let w = width as f32;
    let ordinal = caption_ordinal(number, photos);
    let Some(ordinal) = text_layout(&ordinal, w - 2.0 * CAPTION_PAD) else { return };
    let prefix = ordinal.width.ceil() + CAPTION_GAP;
    if let Some(label) = fitted_caption_name(name, w - prefix - 2.0 * CAPTION_PAD - 2.0) {
        // Translate the old centred filename by whole pixels. Keep its fractional glyph origin,
        // so ordinary short labels retain the established raster appearance.
        let name_x = (w - label.width) / 2.0 + (prefix / 2.0).round();
        let ordinal_x = name_x - prefix;
        let split = (name_x - CAPTION_GAP / 2.0).floor().max(0.0) as usize;
        paint_caption_text(caption, &ordinal, ordinal_x, 0, split);
        paint_caption_text(caption, &label, name_x, split, width);
    } else {
        paint_caption_text(caption, &ordinal, (w - ordinal.width) / 2.0, 0, width);
    }
}

fn blit(dst: &mut Rgba8, src: &Rgba8, x: usize, y: usize) -> Result<(), String> {
    if x.checked_add(src.width).is_none_or(|w| w > dst.width) || y.checked_add(src.height).is_none_or(|h| h > dst.height) {
        return Err("contact sheet image outside page".into());
    }
    for row in 0..src.height {
        let start = (y + row) * dst.width + x;
        let a = dst.data.get_mut(start..start + src.width).ok_or("invalid page buffer")?;
        let b = src.data.get(row * src.width..(row + 1) * src.width).ok_or("invalid render buffer")?;
        for (dst, src) in a.iter_mut().zip(b) {
            let alpha = u32::from(src[3]);
            for channel in 0..3 {
                dst[channel] = ((u32::from(src[channel]) * alpha + u32::from(dst[channel]) * (255 - alpha) + 127) / 255) as u8;
            }
            dst[3] = 255;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_settings_and_selection() {
        let mut s = Session::with_demo();
        for p in [
            json!({"columns": 0}),
            json!({"rows": 11}),
            json!({"paper": "poster"}),
            json!({"landscape": "yes"}),
            json!({"typo": 2}),
            json!({"ids": ["bad"]}),
            json!({"ids": []}),
        ] {
            assert!(prepare(&mut s, &p).is_err(), "{p}");
        }
        let a = Options::default().layout().unwrap();
        let b = Options { landscape: true, ..Default::default() }.layout().unwrap();
        assert_eq!((a.width, a.height), (b.height, b.width));
        let id = s.catalog.photos().next().unwrap().id.0;
        assert!(prepare(&mut s, &json!({"ids": [id, u64::MAX]})).is_err());
        assert!(prepare(&mut s, &json!({"ids": vec![id; 1001]})).is_err());
        assert!(prepare(&mut s, &json!({"ids": vec![id; 101], "columns": 1, "rows": 1})).is_err());
    }

    #[test]
    fn transparent_pixels_composite_over_white() {
        let mut dst = Rgba8::filled(3, 1, [255; 4]);
        let src = Rgba8 { width: 3, height: 1, data: vec![[0, 0, 0, 0], [255, 0, 0, 128], [10, 20, 30, 255]] };
        blit(&mut dst, &src, 0, 0).unwrap();
        assert_eq!(dst.data, vec![[255; 4], [255, 127, 127, 255], [10, 20, 30, 255]]);
        assert!(blit(&mut dst, &src, usize::MAX, 0).is_err());
    }

    #[test]
    fn unicode_captions_are_rasterized() {
        assert_eq!(caption_text("very-long-éééé-filename.jpg", 140), "very-….jpg");
        assert_eq!(caption_text("café\n.jpg", 300), "café .jpg");
        let mut img = Rgba8::filled(360, 28, [255; 4]);
        draw_watermark(
            &mut img,
            &Watermark {
                text: "Été – Straße café.jpg".into(),
                size: 0.5,
                opacity: 1.0,
                anchor: Anchor::Center,
                inset_x: 0.0,
                inset_y: 0.0,
                color: [32; 3],
                shadow: false,
                ..Default::default()
            },
        );
        assert!(img.data.iter().filter(|p| p[0] < 128).count() > 100);
        let mut ascii = Rgba8::filled(360, 28, [255; 4]);
        draw_watermark(
            &mut ascii,
            &Watermark {
                text: "Ete - Strasse cafe.jpg".into(),
                size: 0.5,
                opacity: 1.0,
                anchor: Anchor::Center,
                inset_x: 0.0,
                inset_y: 0.0,
                color: [32; 3],
                shadow: false,
                ..Default::default()
            },
        );
        assert_ne!(img, ascii);
    }

    #[test]
    fn caption_ordinals_distinguish_duplicate_names_and_fit_dense_sheets() {
        assert_eq!(caption_ordinal(1, 10), "01");
        assert_eq!(caption_ordinal(10, 10), "10");
        assert_eq!(caption_ordinal(81, 1000), "0081");
        assert_eq!(caption_ordinal(1000, 1000), "1000");
        let dense = Options { columns: 8, rows: 10, ..Default::default() }.layout().unwrap();
        let w = dense.cell_w - 16;
        assert_eq!(w, 124);
        let render = |number, name: &str| {
            let mut img = Rgba8::filled(w, 28, [255; 4]);
            draw_caption(&mut img, name, number, 1000);
            img
        };
        let first = render(999, "same.jpg");
        let last = render(1000, "same.jpg");
        let unavailable = render(1000, "\n\t");
        for caption in [&first, &last, &unavailable] {
            assert!(caption.data.iter().filter(|p| p[0] < 145).count() > 15);
        }
        assert_ne!(first, last, "duplicate filenames still get separate tile numbers");
        let long = "e\u{301}—日本語—".repeat(20) + ".jpg";
        let accented = render(1000, &long);
        assert!(accented.data.iter().filter(|p| p[0] < 145).count() > 15);
    }

    #[test]
    fn pagination_xref_and_cancellation() {
        let mut s = Session::with_demo();
        let ids: Vec<_> = s.catalog.photos().take(3).map(|p| p.id.0).collect();
        let p = json!({"ids": ids, "columns": 1, "rows": 2, "captions": false});
        let mut seen = Vec::new();
        let doc = prepare(&mut s, &p)
            .unwrap()
            .run(&mut |i, _| {
                seen.push(i);
                true
            })
            .unwrap();
        assert_eq!((doc.pages, doc.photos), (2, 3));
        assert_eq!(seen, vec![0, 1, 2, 3]);
        let text = String::from_utf8_lossy(&doc.bytes);
        assert!(text.contains("/Count 2 /Kids [3 0 R 6 0 R]"));
        let xref = text.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse::<usize>().unwrap();
        assert!(doc.bytes[xref..].starts_with(b"xref\n0 9\n"));
        let xref_text = std::str::from_utf8(&doc.bytes[xref..]).unwrap();
        for (index, line) in xref_text.lines().skip(3).take(8).enumerate() {
            let offset = line.split_whitespace().next().unwrap().parse::<usize>().unwrap();
            assert!(doc.bytes[offset..].starts_with(format!("{} 0 obj\n", index + 1).as_bytes()));
        }
        assert!(prepare(&mut s, &p).unwrap().run(&mut |_, _| false).is_err());
    }

    fn first_page(bytes: &[u8]) -> Rgba8 {
        let start = bytes.windows(2).position(|v| v == [0xff, 0xd8]).unwrap();
        let end = bytes[start..].windows(2).position(|v| v == [0xff, 0xd9]).unwrap() + start + 2;
        lightcraft_codecs::decode(&bytes[start..end], Default::default()).unwrap().to_srgb8()
    }

    #[test]
    fn sheet_uses_current_edits_and_captions() {
        let mut s = Session::with_demo();
        let p = json!({"columns": 1, "rows": 2, "captions": false});
        let plain = first_page(&prepare(&mut s, &p).unwrap().run(&mut |_, _| true).unwrap().bytes);
        s.execute("develop.set", &json!({"control": "light.exposure", "value": 2.0})).unwrap();
        let bright = first_page(&prepare(&mut s, &p).unwrap().run(&mut |_, _| true).unwrap().bytes);
        let sum = |img: &Rgba8| img.data.iter().map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2])).sum::<u64>();
        assert!(sum(&bright) > sum(&plain), "sheet ignored develop settings");
        let captions = first_page(&prepare(&mut s, &json!({"columns": 1, "rows": 2})).unwrap().run(&mut |_, _| true).unwrap().bytes);
        assert!(sum(&captions) < sum(&bright), "captions absent from PDF pixels");
        assert_eq!((plain.width, plain.height), (1240, 1754));
    }

    const CAPTION_WITNESS_NAMES: [&str; 10] = [
        "01-Market-landscape.jpg",
        "02-Studio-portrait.png",
        "03-Square-details.jpg",
        "04-Panorama.png",
        "05-Tall-sign.jpg",
        "06-Four-thirds.jpg",
        "07-EXIF-rotate.jpg",
        "08-Three-two.png",
        "2027-01-01-street-photography-session-ALPHA-Houston-edit-candidate-final.jpg",
        "2027-01-01-street-photography-session-BETA-Houston-edit-candidate-final.jpg",
    ];

    // ALPHA/BETA occupy the same absolute raster cell, on different pages.
    // This prevents identical glyphs from appearing different solely because
    // of JPEG block alignment. Both are landscape here to keep their photo
    // pixels well away from the caption. The other eight vary in aspect.
    const CAPTION_WITNESS_ORDER: [usize; 10] = [8, 0, 1, 2, 3, 4, 9, 5, 6, 7];

    fn caption_witness_dimensions(index: usize) -> (usize, usize) {
        [(720, 480), (480, 720), (600, 600), (850, 360), (360, 850), (720, 540), (630, 420), (630, 420), (800, 450), (800, 450)][index]
    }

    fn caption_witness_pixel(x: usize, y: usize, w: usize, h: usize, index: usize) -> [u8; 4] {
        let marker = w.min(h) / 10;
        let inset = 3;
        let left = (inset..inset + marker).contains(&x);
        let right = (w - inset - marker..w - inset).contains(&x);
        let top = (inset..inset + marker).contains(&y);
        let bottom = (h - inset - marker..h - inset).contains(&y);
        match (left, right, top, bottom) {
            (true, _, true, _) => [240, 12, 12, 255],
            (_, true, true, _) => [12, 240, 12, 255],
            (true, _, _, true) => [12, 12, 240, 255],
            (_, true, _, true) => [240, 240, 12, 255],
            _ => {
                // Every photograph also has its own neutral center. Its
                // luminance rank (not original bytes) witnesses ID order.
                let gray = 35 + index as u8 * 20;
                [gray, gray, gray, 255]
            }
        }
    }

    fn caption_witness_file(path: &std::path::Path, index: usize) {
        let (w, h) = caption_witness_dimensions(index);
        let img = Rgba8::from_fn(w, h, |x, y| caption_witness_pixel(x, y, w, h, index));
        let image = lightcraft_codecs::EncodeImage::rgba8(&img);
        let bytes = if path.extension().and_then(|e| e.to_str()) == Some("png") {
            lightcraft_codecs::encode_png(&image, &Default::default()).unwrap()
        } else {
            let exif = (index == 6).then(|| {
                lightcraft_meta::write_exif(&lightcraft_meta::Metadata {
                    orientation: Some(lightcraft_meta::Orientation::Rotate90),
                    ..Default::default()
                })
            });
            lightcraft_codecs::encode_jpeg(
                &image,
                96,
                Default::default(),
                &lightcraft_codecs::EncodeMeta { exif: exif.as_deref(), ..Default::default() },
            )
            .unwrap()
        };
        std::fs::write(path, bytes).unwrap();
    }

    fn caption_witness_import(base: &std::path::Path) -> (Session, [u64; 10]) {
        let input = base.join("input");
        std::fs::create_dir_all(&input).unwrap();
        let paths: Vec<_> = CAPTION_WITNESS_NAMES.iter().map(|name| input.join(name)).collect();
        for (i, path) in paths.iter().enumerate() {
            caption_witness_file(path, i);
        }
        let mut s = Session::new().with_fs();
        s.open_library(base.join("library"), false).unwrap();
        s.execute("library.xmpPreferences", &json!({"autoWrite":false})).unwrap();
        s.execute("reads.pause", &json!({"on":true})).unwrap();
        let imported = s.execute("library.import", &json!({"paths":paths,"mode":"add"})).unwrap();
        assert_eq!(imported["imported"].as_array().unwrap().len(), 10, "{imported}");
        assert_eq!(imported["failed"], json!([]), "{imported}");
        assert_eq!(imported["duplicates"], json!([]), "{imported}");
        let ids = std::array::from_fn(|index| s.catalog.photos().find(|p| p.file_name == CAPTION_WITNESS_NAMES[index]).unwrap().id.0);
        (s, ids)
    }

    // The native Quick PDF writer has one DCTDecode stream per page. Read its
    // declared stream length rather than guessing an EOI marker in the bytes.
    // This is a raster-pdf witness only, not a searchable PDF text contract.
    fn caption_witness_pdf_pages(bytes: &[u8], l: &Layout) -> Vec<Rgba8> {
        let marker = b"/Filter /DCTDecode /Length ";
        let stream = b" >>\nstream\n";
        let mut pos = 0;
        let mut pages = Vec::new();
        while let Some(at) = bytes[pos..].windows(marker.len()).position(|v| v == marker) {
            let after = pos + at + marker.len();
            let end = bytes[after..].windows(stream.len()).position(|v| v == stream).unwrap() + after;
            let len = std::str::from_utf8(&bytes[after..end]).unwrap().parse::<usize>().unwrap();
            let start = end + stream.len();
            let finish = start.checked_add(len).unwrap();
            let jpg = bytes.get(start..finish).expect("declared PDF image stream");
            assert!(jpg.starts_with(&[0xff, 0xd8]) && jpg.ends_with(&[0xff, 0xd9]));
            pages.push(lightcraft_codecs::decode(jpg, Default::default()).unwrap().to_srgb8());
            pos = finish;
        }
        assert_eq!(pages.len(), 2);
        let (w, h) = l.points;
        let media = format!("/MediaBox [0 0 {w:.2} {h:.2}]");
        assert_eq!(bytes.windows(media.len()).filter(|w| *w == media.as_bytes()).count(), 2);
        for page in &pages {
            assert_eq!((page.width, page.height), (l.width, l.height));
        }
        pages
    }

    fn caption_witness_export(s: &mut Session, ids: &[u64], path: &std::path::Path, paper: &str, captions: bool) -> Vec<Rgba8> {
        assert!(!path.exists(), "fresh test-only destination");
        let receipt = s
            .execute("export.contactSheet", &json!({"path":path,"ids":ids,"paper":paper,"landscape":false,"columns":2,"rows":3,"captions":captions}))
            .unwrap();
        assert_eq!(receipt["path"], path.to_string_lossy().as_ref(), "{receipt}");
        assert_eq!(receipt["pages"], 2, "{receipt}");
        assert_eq!(receipt["photos"], 10, "{receipt}");
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(receipt["bytes"].as_u64(), Some(bytes.len() as u64), "{receipt}");
        let l = Options { paper: paper.into(), columns: 2, rows: 3, ..Default::default() }.layout().unwrap();
        caption_witness_pdf_pages(&bytes, &l)
    }

    fn caption_witness_slot(i: usize, l: &Layout) -> (usize, usize, usize) {
        let slot = i % 6;
        (i / 6, 60 + slot % 2 * l.cell_w, 60 + slot / 2 * l.cell_h)
    }

    fn caption_witness_marker(p: [u8; 4]) -> Option<usize> {
        let [r, g, b, _] = p;
        match (r > 145, g > 145, b > 145, r < 105, g < 105, b < 105) {
            (true, _, _, _, true, true) => Some(0),
            (_, true, _, true, _, true) => Some(1),
            (_, _, true, true, true, _) => Some(2),
            (true, true, _, _, _, true) => Some(3),
            _ => None,
        }
    }

    fn caption_witness_fit_slot(pages: &[Rgba8], l: &Layout, i: usize) -> u8 {
        let (page, x, y) = caption_witness_slot(i, l);
        let p = &pages[page];
        let mut corners = [0usize; 4];
        for row in y..y + l.cell_h - 40 {
            for col in x..x + l.cell_w {
                if let Some(marker) = caption_witness_marker(p.data[row * p.width + col]) {
                    corners[marker] += 1;
                }
            }
        }
        assert!(corners.iter().all(|&count| count >= 16), "slot {} lost a unique corner marker: {corners:?}", i + 1);
        p.data[(y + (l.cell_h - 40) / 2) * p.width + x + l.cell_w / 2][0]
    }

    fn caption_witness_fit_and_order(pages: &[Rgba8], l: &Layout, order: &[usize; 10]) {
        // Each of forty source corner markers is unique within its cell.
        // The neutral center rank confirms the explicit ID order, including
        // the two photographs whose captions are compared across pages.
        let mut center = [0; 10];
        for (i, &index) in order.iter().enumerate() {
            center[index] = caption_witness_fit_slot(pages, l, i);
        }
        assert!(center.windows(2).all(|p| p[0] < p[1]), "the output centers did not follow the ten authored ID ranks: {center:?}");
    }

    struct CaptionWitnessInk {
        width: usize,
        height: usize,
        ink: Vec<bool>,
    }

    impl CaptionWitnessInk {
        fn from_region(image: &Rgba8, x: usize, y: usize, width: usize, height: usize) -> Self {
            let mut ink = Vec::with_capacity(width * height);
            for row in y..y + height {
                ink.extend(image.data[row * image.width + x..row * image.width + x + width].iter().map(|p| p[0..3].iter().all(|&v| v < 145)));
            }
            Self { width, height, ink }
        }

        fn count(&self) -> usize {
            self.ink.iter().filter(|&&on| on).count()
        }

        // The glyph result is what is compared, not file bytes or hashes.
        fn different_pixels(&self, other: &Self) -> usize {
            assert_eq!((self.width, self.height), (other.width, other.height));
            self.ink.iter().zip(&other.ink).filter(|(a, b)| a != b).count()
        }
    }

    fn caption_witness_ink(pages: &[Rgba8], l: &Layout, i: usize) -> CaptionWitnessInk {
        let (page, x, y) = caption_witness_slot(i, l);
        CaptionWitnessInk::from_region(&pages[page], x + 8, y + l.cell_h - 36, l.cell_w - 16, 28)
    }

    fn caption_witness_short_reference(name: &str, width: usize) -> CaptionWitnessInk {
        let mut reference = Rgba8::filled(width, 28, [255; 4]);
        draw_watermark(
            &mut reference,
            &Watermark {
                text: name.into(),
                size: 0.5,
                opacity: 1.0,
                anchor: Anchor::Center,
                inset_x: 0.0,
                inset_y: 0.0,
                color: [32; 3],
                shadow: false,
                ..Default::default()
            },
        );
        CaptionWitnessInk::from_region(&reference, 0, 0, width, 28)
    }

    fn caption_witness_short_name_visible(actual: &CaptionWitnessInk, reference: &CaptionWitnessInk) -> bool {
        assert_eq!((actual.width, actual.height), (reference.width, reference.height));
        let expected: Vec<_> =
            reference.ink.iter().enumerate().filter_map(|(i, on)| on.then_some((i % reference.width, i / reference.width))).collect();
        let left = expected.iter().map(|p| p.0).min().unwrap();
        let right = expected.iter().map(|p| p.0).max().unwrap();
        let width = right - left + 1;
        // Match the literal short filename anywhere in the band. This lets
        // a future stable sequence prefix coexist with the readable name.
        (0..=actual.width - width).any(|start| {
            let overlap = expected.iter().filter(|&&(x, y)| actual.ink[y * actual.width + start + x - left]).count();
            let actual_ink = (0..actual.height)
                .map(|row| actual.ink[row * actual.width + start..row * actual.width + start + width].iter().filter(|&&on| on).count())
                .sum::<usize>();
            overlap * 100 >= expected.len() * 85 && overlap * 100 >= actual_ink * 85
        })
    }

    fn caption_witness_assert_short_and_disabled(visible: &[Rgba8], hidden: &[Rgba8], l: &Layout) {
        // A short ordinary caption is genuinely rasterized, not just
        // announced by a progress callback or present in catalog metadata.
        let short = caption_witness_ink(visible, l, 1);
        let reference = caption_witness_short_reference(CAPTION_WITNESS_NAMES[0], short.width);
        assert!(short.count() > 50);
        assert!(caption_witness_short_name_visible(&short, &reference), "short caption glyphs no longer show the full filename");
        for i in [0, 1, 6] {
            assert!(caption_witness_ink(hidden, l, i).count() <= 2, "captions disabled but label pixels remain in slot {}", i + 1);
        }
    }

    fn caption_witness_assert_stable(repeat: &[Rgba8], l: &Layout, alpha: &CaptionWitnessInk, beta: &CaptionWitnessInk) {
        for (i, ink) in [(0, alpha), (6, beta)] {
            let later = caption_witness_ink(repeat, l, i);
            assert!(ink.different_pixels(&later) <= 2, "same sheet/order produced an unstable label in slot {}", i + 1);
        }
    }

    fn caption_witness_assert_distinct(alpha: &CaptionWitnessInk, beta: &CaptionWitnessInk) {
        assert!(alpha.count() > 50 && beta.count() > 50, "both long filenames must actually have visible glyphs");
        // Eight strong-ink pixels of margin against minor JPEG artifacts.
        // A stable ID/sequence or a collision-aware filename may satisfy it.
        let different = alpha.different_pixels(beta);
        assert!(
            different >= 8,
            "two independent long names are visually indistinguishable in their captions: {different} dark-glyph pixels differ; {} / {}",
            CAPTION_WITNESS_NAMES[8],
            CAPTION_WITNESS_NAMES[9]
        );
    }

    #[test]
    fn native_quick_contact_sheet_keeps_long_captions_distinguishable_and_photos_fit() {
        let root = crate::tests::TestDir::new("contact-caption-collision");
        let base = std::fs::canonicalize(&*root).unwrap();
        let (mut s, native_ids) = caption_witness_import(&base);
        let ids = CAPTION_WITNESS_ORDER.map(|i| native_ids[i]);
        let l = Options { paper: "letter".into(), columns: 2, rows: 3, ..Default::default() }.layout().unwrap();
        assert_eq!((l.width, l.height), (1275, 1650));
        let visible = caption_witness_export(&mut s, &ids, &base.join("with-captions.pdf"), "letter", true);
        let hidden = caption_witness_export(&mut s, &ids, &base.join("no-captions.pdf"), "letter", false);
        let repeat = caption_witness_export(&mut s, &ids, &base.join("repeat-captions.pdf"), "letter", true);
        caption_witness_fit_and_order(&visible, &l, &CAPTION_WITNESS_ORDER);
        caption_witness_assert_short_and_disabled(&visible, &hidden, &l);

        let alpha = caption_witness_ink(&visible, &l, 0);
        let beta = caption_witness_ink(&visible, &l, 6);
        caption_witness_assert_stable(&repeat, &l, &alpha, &beta);
        s.close_library().unwrap();

        // Late guard across the same cell on different pages. All forty
        // corner markers, two Letter pages, order, short label and no-label
        // controls have already been witnessed. Old middle ellipsis failed.
        caption_witness_assert_distinct(&alpha, &beta);
    }

    #[test]
    fn native_quick_contact_sheet_disambiguates_long_captions_on_the_same_page() {
        let root = crate::tests::TestDir::new("contact-caption-same-page");
        let base = std::fs::canonicalize(&*root).unwrap();
        let (mut s, ids) = caption_witness_import(&base);
        let l = Options { paper: "a4".into(), columns: 2, rows: 3, ..Default::default() }.layout().unwrap();
        assert_eq!((l.width, l.height), (1240, 1754));
        // A4's 560px cell width is a multiple of the 16px JPEG MCU.
        // Names 9 and 10 are adjacent on page two, same raster alignment,
        // so a page-only prefix cannot falsely solve this collision.
        assert_eq!(l.cell_w % 16, 0);
        let pages = caption_witness_export(&mut s, &ids, &base.join("ordered-captions.pdf"), "a4", true);
        caption_witness_fit_and_order(&pages, &l, &std::array::from_fn(|i| i));
        let alpha = caption_witness_ink(&pages, &l, 8);
        let beta = caption_witness_ink(&pages, &l, 9);
        s.close_library().unwrap();
        caption_witness_assert_distinct(&alpha, &beta);
    }
}
