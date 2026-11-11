//! `preview.png`: the gallery thumbnail, 512 pixels on the long side, opaque RGB.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "thumbnail sizes are small positive integers"
)]

use image::ImageEncoder as _;
use tiny_skia::Pixmap;

use crate::cache::LayerCache;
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

/// The thumbnail's pixels from the layer cache (call `ensure` first).
pub fn render(cache: &LayerCache, drawing: &Drawing) -> Option<Pixmap> {
    let (w, h) = preview_size(drawing.width, drawing.height);
    cache.flatten_scaled(drawing, w, h)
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
}
