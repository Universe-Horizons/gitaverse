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

/// What the frame shows: when only the cache's revision moved on by a live stroke's
/// rectangles, only those rectangles are composited again.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FrameKey {
    base: BaseKey,
    active: usize,
    layer: (bool, u32),
    symmetry: bool,
}

/// The view's compositor and its buffers.
#[derive(Debug, Default)]
pub struct Viewport {
    frame: Option<Pixmap>,
    base: Option<(BaseKey, Pixmap, Pixmap)>,
    /// What `frame` shows and the cache revision it shows.
    drawn: Option<(FrameKey, u64)>,
    /// The device rectangle `(x, y, width, height)` composited by the last
    /// [`Viewport::render`] (`None`: all of it).
    last_damage: Option<(u32, u32, u32, u32)>,
    /// The frame in GPUI's byte order (BGRA), updated where the frame changed.
    bgra: Vec<u8>,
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
        let frame_key = FrameKey {
            base: key,
            active,
            layer: {
                let e = drawing.layer_effect(active);
                (e.visible, e.opacity.to_bits())
            },
            symmetry,
        };
        if self
            .frame
            .as_ref()
            .is_none_or(|f| (f.width(), f.height()) != size)
        {
            self.frame = Pixmap::new(size.0, size.1);
            self.drawn = None;
        }
        // Only a live stroke drew since the last frame: composite just its rectangles.
        let damage = match self.drawn {
            Some((k, rev)) if k == frame_key => cache.damage_since(rev),
            _ => None,
        };
        self.drawn = Some((frame_key, cache.revision()));
        let (_, below, above) = self.base.as_ref()?;
        let frame = self.frame.as_mut()?;
        let effect = drawing.layer_effect(active);
        let layer = effect.visible.then_some(effect);
        let ruler = if symmetry {
            ruler(drawing, view, style)
        } else {
            None
        };
        let damage = damage.map(|d| d.and_then(|rect| device_rect(rect, &t, size)));
        match damage {
            Some(None) => {
                self.last_damage = Some((0, 0, 0, 0));
            }
            Some(Some(r)) => {
                self.last_damage = Some((r.x() as u32, r.y() as u32, r.width(), r.height()));
                // The rectangle alone, in a buffer of its size, then copied into the frame.
                let mut part = Pixmap::new(r.width(), r.height())?;
                let shift = t.post_translate(-(r.x() as f32), -(r.y() as f32));
                copy_area(&mut part, below, r);
                if let (Some(layer), Some(px)) = (layer, cache.active_pixels()) {
                    part.draw_pixmap(
                        0,
                        0,
                        px.as_ref(),
                        &pixmap_paint(layer.opacity, zoom),
                        shift,
                        None,
                    );
                }
                part.draw_pixmap(
                    -r.x(),
                    -r.y(),
                    above.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
                if let Some((path, paint, stroke)) = &ruler {
                    part.stroke_path(path, paint, stroke, shift, None);
                }
                paste_area(frame, &part, r);
            }
            None => {
                self.last_damage = None;
                frame.data_mut().copy_from_slice(below.data());
                if let (Some(layer), Some(px)) = (layer, cache.active_pixels()) {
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
                if let Some((path, paint, stroke)) = &ruler {
                    frame.stroke_path(path, paint, stroke, t, None);
                }
            }
        }
        self.frame.as_ref()
    }

    /// The device rectangle the last [`Viewport::render`] composited again: `None` when it
    /// composited the whole frame, an empty rectangle when nothing changed.
    pub fn last_damage(&self) -> Option<(u32, u32, u32, u32)> {
        self.last_damage
    }

    /// The last rendered frame as an image GPUI can paint (BGRA): only the rows of the
    /// rectangle the last [`Viewport::render`] composited are converted again.
    pub fn image(&mut self) -> Option<Arc<gpui::RenderImage>> {
        let frame = self.frame.as_ref()?;
        let (w, h) = (frame.width(), frame.height());
        let len = frame.data().len();
        let whole = self.bgra.len() != len;
        let (x, y, rw, rh) = match self.last_damage {
            Some(r) if !whole => r,
            _ => (0, 0, w, h),
        };
        if whole {
            self.bgra = vec![0; len];
        }
        let stride = w as usize * 4;
        let (from, to) = (x as usize * 4, (x + rw) as usize * 4);
        for row in y as usize..(y + rh) as usize {
            let at = row * stride;
            let src = &frame.data()[at + from..at + to];
            let dst = &mut self.bgra[at + from..at + to];
            for (d, s) in dst
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src.as_chunks::<4>().0)
            {
                *d = [s[2], s[1], s[0], s[3]];
            }
        }
        let buffer = image::RgbaImage::from_raw(w, h, self.bgra.clone())?;
        Some(Arc::new(gpui::RenderImage::new([image::Frame::new(
            buffer,
        )])))
    }

    /// The bytes of the view's buffers.
    pub fn memory_bytes(&self) -> usize {
        self.frame.as_ref().map_or(0, |f| f.data().len())
            + self.bgra.len()
            + self
                .base
                .as_ref()
                .map_or(0, |(_, a, b)| a.data().len() + b.data().len())
    }

    /// Drops the buffers.
    pub fn clear(&mut self) {
        self.frame = None;
        self.base = None;
        self.drawn = None;
        self.bgra = Vec::new();
    }
}

/// The symmetry ruler: a dashed line down the canvas's centre.
fn ruler(
    drawing: &Drawing,
    view: &ViewTransform,
    style: FrameStyle,
) -> Option<(tiny_skia::Path, Paint<'static>, Stroke)> {
    let axis = drawing.symmetry_axis();
    let mut pb = PathBuilder::new();
    pb.move_to(axis, 0.0);
    pb.line_to(axis, dim(drawing.height));
    let path = pb.finish()?;
    let mut paint = Paint::default();
    paint.set_color(color(style.ruler));
    paint.anti_alias = true;
    let w = 1.5 / view.zoom.max(0.01);
    let stroke = Stroke {
        width: w,
        dash: StrokeDash::new(vec![8.0 * w, 5.0 * w], 0.0),
        ..Stroke::default()
    };
    Some((path, paint, stroke))
}

/// The device pixels a canvas rectangle covers through `t`, grown by two pixels for the
/// filtering and clamped to the frame; `None` when it is off the frame.
fn device_rect(
    rect: crate::raster::PixelRect,
    t: &Transform,
    size: (u32, u32),
) -> Option<tiny_skia::IntRect> {
    let corners = [
        (rect.x0, rect.y0),
        (rect.x1, rect.y0),
        (rect.x0, rect.y1),
        (rect.x1, rect.y1),
    ];
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in corners {
        let mut p = tiny_skia::Point::from_xy(x as f32, y as f32);
        t.map_point(&mut p);
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    let x0 = ((x0 - 2.0).floor().max(0.0)) as u32;
    let y0 = ((y0 - 2.0).floor().max(0.0)) as u32;
    let x1 = ((x1 + 2.0).ceil().max(0.0) as u32).min(size.0);
    let y1 = ((y1 + 2.0).ceil().max(0.0) as u32).min(size.1);
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    tiny_skia::IntRect::from_xywh(x0.cast_signed(), y0.cast_signed(), x1 - x0, y1 - y0)
}

/// Copies area `r` of `src` (frame-sized) into `dst` (the size of `r`).
fn copy_area(dst: &mut Pixmap, src: &Pixmap, r: tiny_skia::IntRect) {
    let (sw, row) = (src.width() as usize * 4, r.width() as usize * 4);
    let x = r.x() as usize * 4;
    let s = src.data();
    let d = dst.data_mut();
    for i in 0..r.height() as usize {
        let from = (r.y() as usize + i) * sw + x;
        d[i * row..(i + 1) * row].copy_from_slice(&s[from..from + row]);
    }
}

/// Copies `src` (the size of `r`) into area `r` of `dst` (frame-sized).
fn paste_area(dst: &mut Pixmap, src: &Pixmap, r: tiny_skia::IntRect) {
    let (dw, row) = (dst.width() as usize * 4, r.width() as usize * 4);
    let x = r.x() as usize * 4;
    let s = src.data();
    let d = dst.data_mut();
    for i in 0..r.height() as usize {
        let to = (r.y() as usize + i) * dw + x;
        d[to..to + row].copy_from_slice(&s[i * row..(i + 1) * row]);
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
            dynamics: None,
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

    #[test]
    fn a_live_stroke_recomposites_only_its_rectangle_and_matches_a_full_frame() {
        use crate::editor::Editor;
        use crate::pressure::PenSample;
        let mut d = Drawing::new(400, 300);
        d.layers.push(crate::model::Layer::new("Top"));
        let mut e = Editor::new(crate::model::Notebook::from_drawing(d), (500.0, 400.0));
        e.view.rotate_about((250.0, 200.0), 0.3);
        e.ensure_cache();
        let mut vp = Viewport::default();
        let style = STYLE;
        let frame = |vp: &mut Viewport, e: &Editor| {
            vp.render(
                e.cache(),
                e.drawing(),
                e.active(),
                &e.view,
                1.0,
                (500, 400),
                style,
                true,
            )
            .cloned()
            .unwrap()
        };
        frame(&mut vp, &e);
        assert_eq!(vp.last_damage(), None, "the first frame is drawn whole");
        frame(&mut vp, &e);
        assert_eq!(vp.last_damage(), Some((0, 0, 0, 0)), "nothing changed");
        let pen = PenSample {
            pressure: 1.0,
            tilt: None,
        };
        let t0 = std::time::Instant::now();
        e.begin_stroke((100.0, 100.0), pen, t0).unwrap();
        for i in 1..=8u64 {
            e.extend_stroke(
                (100.0 + i as f32 * 6.0, 100.0 + i as f32 * 3.0),
                pen,
                t0 + std::time::Duration::from_millis(8 * i),
            );
        }
        let partial = frame(&mut vp, &e);
        let (_, _, w, h) = vp.last_damage().expect("a rectangle");
        assert!(w > 0 && h > 0 && w < 200 && h < 200, "{w} x {h}");
        let image = vp.image().unwrap();
        // The same frame drawn whole from scratch.
        let mut fresh = Viewport::default();
        let whole = frame(&mut fresh, &e);
        // The rectangle is redrawn through a translated copy of the view transform, so
        // bilinear sampling may round a channel differently by one level.
        let close = |a: &[u8], b: &[u8]| {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 1)
        };
        assert!(close(partial.data(), whole.data()));
        let full = to_render_image(&whole).unwrap();
        assert!(close(image.as_bytes(0).unwrap(), full.as_bytes(0).unwrap()));
    }
}
