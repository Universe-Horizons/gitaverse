//! Flattening a drawing without the layer cache: the PNG export, the history's thumbnails and
//! the compare picture.
//!
//! [`render_flat`] draws the visible layers at any scale. Strokes are scaled as vectors (their
//! points and sizes), so an export at 2× stays sharp, and a thumbnail is drawn small instead of
//! being drawn at full size and shrunk. A layer that is translucent or holds eraser strokes is
//! drawn on its own first, as the layer cache does, so its eraser strokes cut through that
//! layer only.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "pixel sizes of a canvas of at most 8192 per side, scaled at most 2×"
)]

use image::ImageEncoder as _;
use tiny_skia::{BlendMode, Color, Pixmap, PixmapPaint, Transform};

use crate::format;
use crate::model::{BrushKind, Drawing, Layer};
use crate::raster;

/// The export scales offered.
pub const SCALES: [u32; 2] = [1, 2];

/// The options of a PNG export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportOptions {
    /// 1 or 2: the image is the canvas size times this.
    pub scale: u32,
    /// Leave the paper out (transparent where nothing is drawn).
    pub transparent: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            scale: 1,
            transparent: false,
        }
    }
}

/// Whether `layer` holds eraser strokes.
pub fn has_eraser(layer: &Layer) -> bool {
    layer
        .strokes
        .iter()
        .any(|s| s.brush == BrushKind::Eraser && !s.is_fill())
}

/// The scale that fits a `width` × `height` canvas in `max_side` pixels (never above 1).
pub fn fit_scale(width: u32, height: u32, max_side: u32) -> f32 {
    let long = width.max(height).max(1);
    (max_side as f32 / long as f32).min(1.0)
}

/// The visible layers of `d` composited at `scale`, on its paper when `background`.
pub fn render_flat(d: &Drawing, scale: f32, background: bool) -> Option<Pixmap> {
    let w = ((d.width as f32 * scale).round() as u32).max(1);
    let h = ((d.height as f32 * scale).round() as u32).max(1);
    let mut out = Pixmap::new(w, h)?;
    if background {
        let bg = d.background;
        out.fill(Color::from_rgba8(bg.r, bg.g, bg.b, 255));
    }
    let mut temp: Option<Pixmap> = None;
    for layer in &d.layers {
        if !layer.visible || layer.opacity <= 0.0 || layer.strokes.is_empty() {
            continue;
        }
        if layer.opacity >= 1.0 && !has_eraser(layer) {
            raster::render_layer_scaled(&mut out, layer, scale);
            continue;
        }
        if temp.is_none() {
            temp = Pixmap::new(w, h);
        }
        let Some(t) = temp.as_mut() else { continue };
        t.fill(Color::TRANSPARENT);
        raster::render_layer_scaled(t, layer, scale);
        out.draw_pixmap(
            0,
            0,
            t.as_ref(),
            &PixmapPaint {
                opacity: layer.opacity.clamp(0.0, 1.0),
                blend_mode: BlendMode::SourceOver,
                quality: tiny_skia::FilterQuality::Nearest,
            },
            Transform::identity(),
            None,
        );
    }
    Some(out)
}

/// Encodes a premultiplied pixmap as an RGBA PNG (straight alpha).
pub fn encode_rgba_png(p: &Pixmap) -> Option<Vec<u8>> {
    let mut rgba = Vec::with_capacity(p.data().len());
    for c in p.pixels() {
        let c = c.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            &rgba,
            p.width(),
            p.height(),
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(out)
}

/// The PNG export of `d`: its visible layers flattened at `options.scale`, on its paper unless
/// `options.transparent`.
pub fn export_png(d: &Drawing, options: ExportOptions) -> Option<Vec<u8>> {
    let scale = options.scale.clamp(1, 2) as f32;
    encode_rgba_png(&render_flat(d, scale, !options.transparent)?)
}

/// A thumbnail of `d`, `max_side` pixels on its long side at most (on its paper).
pub fn thumbnail(d: &Drawing, max_side: u32) -> Option<Pixmap> {
    render_flat(d, fit_scale(d.width, d.height, max_side), true)
}

/// A PNG thumbnail of the `drawing.json` in `json`, `None` when it cannot be read.
pub fn thumbnail_png(json: &[u8], max_side: u32) -> Option<Vec<u8>> {
    let d = format::from_json(json).ok()?;
    crate::preview::encode_png(&thumbnail(&d, max_side)?)
}

/// The renderer `gitaverse-desktop` hands the diff pane: thumbnails of `drawing.json` versions
/// (the diff view crate cannot depend on this one).
#[derive(Debug, Clone, Copy, Default)]
pub struct ThumbnailRenderer;

impl gitaverse_ui_model::imagination::DrawingRenderer for ThumbnailRenderer {
    fn thumbnail_png(&self, drawing_json: &[u8], max_side: u32) -> Option<Vec<u8>> {
        thumbnail_png(drawing_json, max_side)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Rgb8, Stroke, StrokePoint};

    fn drawing() -> Drawing {
        let mut d = Drawing::new(200, 100);
        d.background = Rgb8::new(250, 250, 240);
        let mut s = Stroke {
            brush: BrushKind::Ink,
            color: Rgb8::new(255, 0, 0),
            size: 20.0,
            opacity: 1.0,
            points: vec![
                StrokePoint::new(20.0, 50.0, 1.0),
                StrokePoint::new(180.0, 50.0, 1.0),
            ],
            fill: None,
            dynamics: None,
        };
        s.quantize();
        d.layers[0].strokes.push(s);
        let mut hidden = Layer::new("Hidden");
        hidden.visible = false;
        hidden.strokes.push(Stroke {
            color: Rgb8::new(0, 0, 255),
            ..d.layers[0].strokes[0].clone()
        });
        d.layers.push(hidden);
        d
    }

    #[test]
    fn exports_are_flattened_pngs_at_1x_and_2x() {
        let d = drawing();
        let one = export_png(&d, ExportOptions::default()).unwrap();
        let img = image::load_from_memory(&one).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (200, 100));
        // The paper, opaque; the red line; the hidden blue layer left out.
        assert_eq!(img.get_pixel(2, 2).0, [250, 250, 240, 255]);
        assert_eq!(img.get_pixel(100, 50).0, [255, 0, 0, 255]);
        let two = export_png(
            &d,
            ExportOptions {
                scale: 2,
                transparent: false,
            },
        )
        .unwrap();
        let img2 = image::load_from_memory(&two).unwrap().to_rgba8();
        assert_eq!(img2.dimensions(), (400, 200));
        assert_eq!(img2.get_pixel(200, 100).0, [255, 0, 0, 255]);
        // Twice the size: the line is twice as thick (radius 10 at 1×, 20 at 2×).
        assert_eq!(img2.get_pixel(200, 100 + 17).0[0], 255);
        assert_eq!(img.get_pixel(100, 50 + 17).0, [250, 250, 240, 255]);
        // The same drawing gives the same bytes.
        assert_eq!(export_png(&d, ExportOptions::default()).unwrap(), one);
    }

    #[test]
    fn a_transparent_export_has_no_paper() {
        let img = image::load_from_memory(
            &export_png(
                &drawing(),
                ExportOptions {
                    scale: 1,
                    transparent: true,
                },
            )
            .unwrap(),
        )
        .unwrap()
        .to_rgba8();
        assert_eq!(img.get_pixel(2, 2).0[3], 0);
        assert_eq!(img.get_pixel(100, 50).0, [255, 0, 0, 255]);
    }

    #[test]
    fn thumbnails_fit_and_read_drawing_json() {
        let json = format::to_json(&drawing());
        let png = thumbnail_png(json.as_bytes(), 50).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (50, 25));
        assert!(thumbnail_png(b"not json", 50).is_none());
        assert_eq!(fit_scale(2560, 1600, 5120), 1.0);
    }
}
