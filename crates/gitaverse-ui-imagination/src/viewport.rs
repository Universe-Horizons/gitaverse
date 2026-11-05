//! Composites the canvas into the frame the view paints: the workspace colour, the paper, the
//! layer cache's three buffers through the view transform (pan, zoom, rotation), and the
//! symmetry ruler. The parts that do not change while a stroke is drawn (everything under and
//! over the active layer) are kept at view resolution, so a frame during a stroke costs one
//! transformed draw of the active layer and one blend of the layers above.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "view sizes are small positive integers"
)]

use std::sync::Arc;

use tiny_skia::{
    BlendMode, Color, FilterQuality, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke,
    StrokeDash, Transform,
};

use crate::cache::LayerCache;
use crate::editor::dim;
use crate::model::{Drawing, Rgb8};
use crate::transform::ViewTransform;

/// The colours of the frame around the canvas (from the theme).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameStyle {
    /// The workspace behind the canvas.
    pub workspace: Rgb8,
    /// The canvas outline.
    pub outline: [u8; 4],
    /// The symmetry ruler.
    pub ruler: [u8; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct BaseKey {
    size: (u32, u32),
    matrix: [u32; 6],
    outer: (u64, u64),
    style: [u8; 11],
}

/// The view's compositor and its buffers.
#[derive(Debug, Default)]
pub struct Viewport {
    frame: Option<Pixmap>,
    base: Option<(BaseKey, Pixmap, Pixmap)>,
}

fn quality(zoom: f32) -> FilterQuality {
    if zoom >= 2.0 {
        FilterQuality::Nearest
    } else {
        FilterQuality::Bilinear
    }
}

fn pixmap_paint(opacity: f32, zoom: f32) -> PixmapPaint {
    PixmapPaint {
        opacity: opacity.clamp(0.0, 1.0),
        blend_mode: BlendMode::SourceOver,
        quality: quality(zoom),
    }
}

fn color(c: [u8; 4]) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], c[3])
}

impl Viewport {
    /// Composites a frame of `size` device pixels; `scale` is the window's scale factor.
    /// `None` when the size is empty or a buffer could not be allocated.
    #[expect(
        clippy::too_many_arguments,
        reason = "the inputs of one frame, each from a different owner"
    )]
    pub fn render(
        &mut self,
        cache: &LayerCache,
        drawing: &Drawing,
        active: usize,
        view: &ViewTransform,
        scale: f32,
        size: (u32, u32),
        style: FrameStyle,
        symmetry: bool,
    ) -> Option<&Pixmap> {
        let t = view.to_skia(scale);
        let zoom = view.zoom * scale;
        let key = BaseKey {
            size,
            matrix: view.matrix().map(f32::to_bits),
            outer: cache.outer_revision(),
            style: [
                style.workspace.r,
                style.workspace.g,
                style.workspace.b,
                style.outline[0],
                style.outline[1],
                style.outline[2],
                style.outline[3],
                (scale * 16.0) as u8,
                0,
                0,
                0,
            ],
        };
        if self.base.as_ref().is_none_or(|(k, _, _)| *k != key) {
            self.base = None;
            let mut below = Pixmap::new(size.0, size.1)?;
            let w = style.workspace;
            below.fill(Color::from_rgba8(w.r, w.g, w.b, 255));
            let canvas = Rect::from_xywh(0.0, 0.0, dim(drawing.width), dim(drawing.height))?;
            let mut outline = Paint::default();
            outline.set_color(color(style.outline));
            outline.anti_alias = true;
            let path = PathBuilder::from_rect(canvas);
            below.stroke_path(
                &path,
                &outline,
                &Stroke {
                    width: 2.0 / view.zoom.max(0.01),
                    ..Stroke::default()
                },
                t,
                None,
            );
            if let Some(p) = cache.below() {
                below.draw_pixmap(0, 0, p.as_ref(), &pixmap_paint(1.0, zoom), t, None);
            }
            let mut above = Pixmap::new(size.0, size.1)?;
            if let Some(p) = cache.above() {
                above.draw_pixmap(0, 0, p.as_ref(), &pixmap_paint(1.0, zoom), t, None);
            }
            self.base = Some((key, below, above));
        }
        let (_, below, above) = self.base.as_ref()?;
        if self
            .frame
            .as_ref()
            .is_none_or(|f| (f.width(), f.height()) != size)
        {
            self.frame = Pixmap::new(size.0, size.1);
        }
        let frame = self.frame.as_mut()?;
        frame.data_mut().copy_from_slice(below.data());
        if let (Some(layer), Some(px)) = (drawing.layers.get(active), cache.active_pixels())
            && layer.visible
        {
            frame.draw_pixmap(
                0,
                0,
                px.as_ref(),
                &pixmap_paint(layer.opacity, zoom),
                t,
                None,
            );
        }
        frame.draw_pixmap(
            0,
            0,
            above.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        if symmetry {
            let axis = drawing.symmetry_axis();
            let mut pb = PathBuilder::new();
            pb.move_to(axis, 0.0);
            pb.line_to(axis, dim(drawing.height));
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(color(style.ruler));
                paint.anti_alias = true;
                let w = 1.5 / view.zoom.max(0.01);
                frame.stroke_path(
                    &path,
                    &paint,
                    &Stroke {
                        width: w,
                        dash: StrokeDash::new(vec![8.0 * w, 5.0 * w], 0.0),
                        ..Stroke::default()
                    },
                    t,
                    None,
                );
            }
        }
        self.frame.as_ref()
    }

    /// The bytes of the view's buffers.
    pub fn memory_bytes(&self) -> usize {
        self.frame.as_ref().map_or(0, |f| f.data().len())
            + self
                .base
                .as_ref()
                .map_or(0, |(_, a, b)| a.data().len() + b.data().len())
    }

    /// Drops the buffers.
    pub fn clear(&mut self) {
        self.frame = None;
        self.base = None;
    }
}

/// The frame as an image GPUI can paint (BGRA). The frame is opaque, so premultiplied and
/// straight alpha are the same.
pub fn to_render_image(frame: &Pixmap) -> Option<Arc<gpui::RenderImage>> {
    let mut bgra = frame.data().to_vec();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(frame.width(), frame.height(), bgra)?;
    Some(Arc::new(gpui::RenderImage::new([image::Frame::new(
        buffer,
    )])))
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
    use crate::model::{BrushKind, Stroke as Line, StrokePoint};

    const STYLE: FrameStyle = FrameStyle {
        workspace: Rgb8::new(10, 10, 20),
        outline: [255, 255, 255, 40],
        ruler: [140, 120, 255, 255],
    };

    #[test]
    fn frames_show_the_canvas_through_the_transform() {
        let mut d = Drawing::new(200, 100);
        d.layers[0].strokes.push(Line {
            brush: BrushKind::Ink,
            color: Rgb8::new(255, 0, 0),
            size: 20.0,
            opacity: 1.0,
            points: vec![
                StrokePoint::new(0.0, 50.0, 1.0),
                StrokePoint::new(200.0, 50.0, 1.0),
            ],
            fill: None,
        });
        let mut cache = LayerCache::new(200, 100);
        cache.ensure(&d);
        let view = ViewTransform::fitted((200.0, 100.0), (400.0, 400.0));
        let mut vp = Viewport::default();
        let frame = vp
            .render(&cache, &d, 0, &view, 1.0, (400, 400), STYLE, true)
            .unwrap();
        let px = |x, y| {
            let c = frame.pixel(x, y).unwrap();
            [c.red(), c.green(), c.blue()]
        };
        assert_eq!(px(5, 5), [10, 10, 20]);
        assert_eq!(px(100, 200), [255, 0, 0]);
        assert_eq!(px(100, 160), [255, 255, 255]);
        // The ruler runs down the middle.
        assert_ne!(px(200, 130), [255, 255, 255]);
        assert_eq!(vp.memory_bytes(), 3 * 400 * 400 * 4);
        let img = to_render_image(vp.frame.as_ref().unwrap()).unwrap();
        assert_eq!(img.as_bytes(0).unwrap().len(), 400 * 400 * 4);
    }
}
