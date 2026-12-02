//! `preview.png`: the gallery thumbnail, 512 pixels on the long side, opaque RGB.
//!
//! It shows the notebook's first page as the canvas shows it, shrunk by area averaging
//! ([`crate::minify`]): each thumbnail pixel is the mean of the canvas area it covers, so a
//! thin line keeps its ink wherever it falls on the thumbnail's pixel grid (a bilinear filter,
//! which this used before, read only the canvas pixels nearest each thumbnail pixel and broke
//! thin lines into dashes or lost them). When the first page is the open one the picture comes
//! from the layer cache ([`render`], a few milliseconds); otherwise a layer cache of that page
//! is built on the background executor ([`render_page`]), which gives the same picture.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "thumbnail sizes are small positive integers"
)]

use image::ImageEncoder as _;
use tiny_skia::Pixmap;

use crate::cache::LayerCache;
use crate::editor::Editor;
use crate::model::Drawing;

/// The long side of a thumbnail.
pub const PREVIEW_LONG_SIDE: u32 = 512;

/// The thumbnail size for a `width` × `height` canvas (never larger than the canvas).
pub fn preview_size(width: u32, height: u32) -> (u32, u32) {
    let long = width.max(height).max(1);
    if long <= PREVIEW_LONG_SIDE {
        return (width.max(1), height.max(1));
    }
    let scale = PREVIEW_LONG_SIDE as f32 / long as f32;
    (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    )
}

/// The thumbnail's pixels from the layer cache (call `ensure` first): its composite
/// area-averaged to [`preview_size`] ([`LayerCache::flatten_scaled`]).
pub fn render(cache: &LayerCache, drawing: &Drawing) -> Option<Pixmap> {
    let (w, h) = preview_size(drawing.width, drawing.height);
    cache.flatten_scaled(drawing, w, h)
}

/// The thumbnail of a page that is not open: a layer cache of it is built as the editor builds
/// one when it shows the page (split at its top layer) and [`render`] reads it, so the picture,
/// and the PNG's bytes, are those of the page open in the editor. It costs a full-size render
/// (tens of milliseconds for a sketch, about a second for 5,000 strokes) and three canvas
/// buffers while it runs, so it belongs on a background executor.
pub fn render_page(drawing: &Drawing) -> Option<Pixmap> {
    let mut cache = LayerCache::new(drawing.width, drawing.height);
    cache.set_active(drawing.layers.len().saturating_sub(1));
    cache.ensure(drawing);
    render(&cache, drawing)
}

/// Where a notebook's thumbnail comes from: see [`source`].
#[derive(Debug, Clone)]
pub enum Source {
    /// The pixels, already made from the layer cache of the open first page.
    Pixels(Pixmap),
    /// The first page, to draw with [`render_page`] (another page is open).
    Page(Drawing),
}

impl Source {
    /// The thumbnail's pixels (for [`Source::Page`], a full-size render: run it in the
    /// background).
    pub fn render(self) -> Option<Pixmap> {
        match self {
            Self::Pixels(p) => Some(p),
            Self::Page(d) => render_page(&d),
        }
    }
}

/// The thumbnail of `editor`'s notebook, which shows its first page: from the layer cache when
/// that page is the open one (call [`Editor::ensure_cache`] first; this is the cheap part, a
/// few milliseconds), else that page, to render with [`Source::render`].
pub fn source(editor: &Editor) -> Option<Source> {
    if editor.page() == 0 {
        return render(editor.cache(), editor.drawing()).map(Source::Pixels);
    }
    let first = &editor.notebook().pages.first()?.drawing;
    Some(Source::Page(first.clone()))
}

/// Encodes a pixmap as an RGB PNG (the paper is opaque, so alpha is dropped). The same pixels
/// always give the same bytes.
pub fn encode_png(p: &Pixmap) -> Option<Vec<u8>> {
    let rgb: Vec<u8> = p
        .pixels()
        .iter()
        .flat_map(|c| {
            let c = c.demultiply();
            [c.red(), c.green(), c.blue()]
        })
        .collect();
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&rgb, p.width(), p.height(), image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(out)
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::unchecked_time_subtraction,
    clippy::float_cmp,
    clippy::assert_is_empty,
    reason = "test data"
)]
mod tests {
    use super::*;
    use crate::model::{BrushKind, Rgb8, Stroke, StrokePoint};

    #[test]
    fn sizes_keep_the_aspect_ratio() {
        assert_eq!(preview_size(2560, 1600), (512, 320));
        assert_eq!(preview_size(1000, 4000), (128, 512));
        assert_eq!(preview_size(300, 200), (300, 200));
    }

    #[test]
    fn thumbnails_are_deterministic_pngs() {
        let mut d = Drawing::new(1024, 512);
        d.layers[0].strokes.push(Stroke {
            brush: BrushKind::Ink,
            color: Rgb8::new(255, 0, 0),
            size: 40.0,
            opacity: 1.0,
            points: vec![
                StrokePoint::new(100.0, 256.0, 1.0),
                StrokePoint::new(900.0, 256.0, 1.0),
            ],
            fill: None,
            dynamics: None,
        });
        let mut cache = LayerCache::new(d.width, d.height);
        cache.ensure(&d);
        let a = encode_png(&render(&cache, &d).unwrap()).unwrap();
        let b = encode_png(&render(&cache, &d).unwrap()).unwrap();
        assert_eq!(a, b);
        let img = image::load_from_memory(&a).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (512, 256));
        assert_eq!(img.get_pixel(256, 128).0, [255, 0, 0]);
        assert_eq!(img.get_pixel(256, 20).0, [255, 255, 255]);
    }

    /// A white 2560 × 1600 canvas with 60 black ink lines 1.4 pixels thick, 20.25 pixels apart
    /// (so they fall at every height on the thumbnail's grid), and their heights.
    fn thin_lines() -> (Drawing, Vec<f32>) {
        let mut d = Drawing::new(2560, 1600);
        let ys: Vec<f32> = (0..60).map(|k| 60.0 + k as f32 * 20.25).collect();
        for &y in &ys {
            let mut s = Stroke {
                brush: BrushKind::Ink,
                color: Rgb8::BLACK,
                size: 1.4,
                opacity: 1.0,
                points: (0..=50)
                    .map(|k| StrokePoint::new(100.0 + k as f32 * 46.0, y, 1.0))
                    .collect(),
                fill: None,
                dynamics: None,
            };
            s.quantize();
            d.layers[0].strokes.push(s);
        }
        (d, ys)
    }

    fn dark(p: &Pixmap, x: u32, y: u32) -> f32 {
        1.0 - f32::from(p.pixel(x, y).unwrap().red()) / 255.0
    }

    #[test]
    fn a_thin_line_keeps_its_ink_in_the_thumbnail_at_every_height() {
        // The default canvas shrinks to a fifth: through a bilinear filter a 1.4 px line showed
        // only where it crossed a sampled canvas row, and was gone at 33 of 60 heights.
        let (d, ys) = thin_lines();
        let mut cache = LayerCache::new(d.width, d.height);
        cache.ensure(&d);
        let canvas = cache.flatten_full(&d).unwrap();
        let thumb = render(&cache, &d).unwrap();
        assert_eq!((thumb.width(), thumb.height()), (512, 320));
        for &y in &ys {
            let rows = (y - 9.0) as u32..(y + 10.0) as u32;
            let width = (500..2000)
                .map(|x| rows.clone().map(|r| dark(&canvas, x, r)).sum::<f32>())
                .sum::<f32>()
                / 1500.0;
            let rows = ((y - 9.5) * 0.2) as u32..((y + 9.5) * 0.2).ceil() as u32;
            let ink = (100..400)
                .map(|x| rows.clone().map(|r| dark(&thumb, x, r)).sum::<f32>())
                .sum::<f32>()
                / 300.0;
            let off = (ink / (width * 0.2) - 1.0).abs();
            assert!(
                off <= 0.03,
                "the line at {y}: ink {ink} for a width of {width}"
            );
        }
    }

    #[test]
    fn the_thumbnail_shows_the_first_page_whichever_page_is_open() {
        let (first, _) = thin_lines();
        let mut nb = crate::model::Notebook::from_drawing(first);
        let mut e = Editor::new(nb.clone(), (1600.0, 1000.0));
        e.add_page();
        e.set_page(0);
        e.ensure_cache();
        let Some(Source::Pixels(open)) = source(&e) else {
            panic!("the open first page comes from its cache");
        };
        e.set_page(1);
        e.ensure_cache();
        let Some(page @ Source::Page(_)) = source(&e) else {
            panic!("another page open: the first page, to draw");
        };
        let drawn = page.render().unwrap();
        assert_eq!(encode_png(&open), encode_png(&drawn));
        // Nothing of the open page shows.
        nb.pages[0].drawing.layers[0].strokes.clear();
        assert_ne!(
            encode_png(&drawn),
            encode_png(&render_page(&nb.pages[0].drawing).unwrap())
        );
    }
}
