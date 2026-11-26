//! Composites the canvas into the frame the view paints: the workspace colour, the paper, the
//! layers through the view transform (pan, zoom, rotation), and the symmetry ruler. The parts
//! that do not change while a stroke is drawn (everything under and over the active layer) are
//! kept at view resolution, so a frame during a stroke costs one transformed draw of the active
//! layer and one blend of the layers above.
//!
//! Zoomed in past one device pixel per canvas pixel (above 50 % on a Retina screen, above 100 %
//! elsewhere), the layers come from [`crate::detail`]: tiles drawn from the vectors at screen
//! resolution, the stroke being drawn included. Otherwise (zoomed out, the detail view off with
//! `GITAVERSE_IMAGINATION_DETAIL=0`, or its tiles over their budget) the layer cache's three
//! canvas-resolution buffers are drawn with bilinear filtering, nearest-neighbour only from 8
//! device pixels per canvas pixel, where single canvas pixels are meant to show.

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
use crate::detail::{Detail, DetailConfig, Plan};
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
    /// Whether the active layer comes from the detail view's tiles.
    tiles: bool,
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
    /// The screen-resolution tiles of a zoomed-in view.
    detail: Detail,
}

/// The filtering of the canvas-resolution buffers at `zoom` device pixels per canvas pixel:
/// bilinear, nearest-neighbour from 8 (to inspect single pixels).
fn quality(zoom: f32) -> FilterQuality {
    if zoom >= 8.0 {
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
        let plan = self
            .detail
            .plan(&t, zoom, size, (drawing.width, drawing.height));
        match &plan {
            Some(plan) => self.detail.sync(plan, cache, drawing, active),
            None => self.detail.clear(),
        }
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
                plan.as_ref().map_or(0, |p| p.step as u8),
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
            let mut above = Pixmap::new(size.0, size.1)?;
            if let Some(plan) = &plan {
                self.detail.draw_below(plan, &mut below, t, drawing);
                self.detail.draw_above(plan, &mut above, t, drawing);
            } else {
                if let Some(p) = cache.below() {
                    below.draw_pixmap(0, 0, p.as_ref(), &pixmap_paint(1.0, zoom), t, None);
                }
                if let Some(p) = cache.above() {
                    above.draw_pixmap(0, 0, p.as_ref(), &pixmap_paint(1.0, zoom), t, None);
                }
            }
            self.base = Some((key, below, above));
        }
        // The active layer from the tiles, unless a stroke is being drawn whose committed shape
        // the editor has not worked out yet (the detail view just came on): that frame shows
        // the cache's display, which has it.
        let live_ready = !cache.is_live() || !cache.live_strokes().is_empty();
        cache.set_wants_live_strokes(plan.is_some());
        let tiles = plan.is_some() && live_ready;
        let frame_key = FrameKey {
            tiles,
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
        if let Some(plan) = plan.as_ref().filter(|_| tiles) {
            self.detail.update_live(plan, cache.live_strokes());
        }
        let detail = &self.detail;
        // The active layer through `t` into `dst`: its tiles, or the cache's buffer.
        let draw_active = |dst: &mut Pixmap, t: Transform| {
            let Some(layer) = layer else {
                return;
            };
            match plan.as_ref().filter(|_| tiles) {
                Some(plan) => detail.draw_active(plan, dst, t, layer.opacity, drawing),
                None => {
                    if let Some(px) = cache.active_pixels() {
                        dst.draw_pixmap(
                            0,
                            0,
                            px.as_ref(),
                            &pixmap_paint(layer.opacity, zoom),
                            t,
                            None,
                        );
                    }
                }
            }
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
                draw_active(&mut part, shift);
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
                draw_active(frame, t);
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
        if let Some(plan) = &plan {
            self.detail.trim(plan);
        }
        self.frame.as_ref()
    }

    /// A viewport whose detail view is set up by `config` (tests and measurements; the default
    /// reads `GITAVERSE_IMAGINATION_DETAIL`).
    pub fn with_detail(config: DetailConfig) -> Self {
        Self {
            detail: Detail::new(config),
            ..Self::default()
        }
    }

    /// What the detail view would draw a frame of `view` with (its step and visible tiles),
    /// `None` when the layer cache would be shown.
    pub fn detail_plan(
        &self,
        view: &ViewTransform,
        scale: f32,
        size: (u32, u32),
        canvas: (u32, u32),
    ) -> Option<Plan> {
        self.detail
            .plan(&view.to_skia(scale), view.zoom * scale, size, canvas)
    }

    /// The detail view's tiles.
    pub fn detail(&self) -> &Detail {
        &self.detail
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

    /// The bytes of the view's buffers (the detail view's tiles included).
    pub fn memory_bytes(&self) -> usize {
        self.detail.memory_bytes()
            + self.frame.as_ref().map_or(0, |f| f.data().len())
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
        self.detail.clear();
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
    use crate::detail::BUDGET;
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
        // Zoomed in to 2 device pixels per canvas pixel: the frame, the two base buffers and
        // the detail view's tiles (the paper's edge and the stroke; nothing above).
        let tiles = vp.detail().memory_bytes();
        assert_eq!(tiles, 4 * 260 * 260 * 4);
        assert_eq!(vp.memory_bytes(), 3 * 400 * 400 * 4 + tiles);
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

    // ---------------------------------------------------------------- the detail view

    fn config(tile: u32, budget: usize) -> DetailConfig {
        DetailConfig {
            enabled: true,
            tile,
            budget,
        }
    }

    fn strokes() -> Vec<Line> {
        use crate::model::Dynamics;
        let mut out = Vec::new();
        for (i, brush) in [
            BrushKind::Ink,
            BrushKind::Pencil,
            BrushKind::Marker,
            BrushKind::Eraser,
        ]
        .into_iter()
        .enumerate()
        {
            let mut s = Line {
                brush,
                color: Rgb8::new(30, 40, 200),
                size: [9.0, 4.0, 24.0, 10.0][i],
                opacity: [1.0, 1.0, 0.8, 1.0][i],
                points: (0..=30)
                    .map(|k| {
                        let t = k as f32 / 30.0;
                        StrokePoint::new(
                            20.0 + 260.0 * t,
                            40.0 + i as f32 * 40.0 + (t * 9.0).sin() * 15.0,
                            0.2 + 0.7 * t,
                        )
                    })
                    .collect(),
                fill: None,
                dynamics: Some(Dynamics::default_for(brush)),
            };
            s.quantize();
            out.push(s);
        }
        out
    }

    fn frame_of(
        vp: &mut Viewport,
        e: &crate::editor::Editor,
        scale: f32,
        size: (u32, u32),
    ) -> Pixmap {
        vp.render(
            e.cache(),
            e.drawing(),
            e.active(),
            &e.view,
            scale,
            size,
            STYLE,
            false,
        )
        .cloned()
        .unwrap()
    }

    fn worst(a: &Pixmap, b: &Pixmap) -> u8 {
        a.data()
            .iter()
            .zip(b.data())
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap()
    }

    #[test]
    fn a_detail_frame_is_the_vector_render_of_the_view() {
        // A 300 x 200 canvas at zoom 2 in a 700 x 500 view: drawn at 2 pixels per canvas pixel,
        // one tile or many, it is the strokes rendered at that scale.
        let mut d = Drawing::new(300, 200);
        d.layers[0].strokes = strokes();
        let mut cache = LayerCache::new(300, 200);
        cache.ensure(&d);
        let mut view = ViewTransform::fitted((300.0, 200.0), (700.0, 500.0));
        view.zoom = 2.0;
        let mut layer = Pixmap::new(600, 400).unwrap();
        crate::raster::render_layer_scaled(&mut layer, &d.layers[0], 2.0);
        let mut direct = Pixmap::new(600, 400).unwrap();
        direct.fill(Color::WHITE);
        direct.draw_pixmap(
            0,
            0,
            layer.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        for tile in [4096, 256, 64] {
            let mut vp = Viewport::with_detail(config(tile, usize::MAX / 4));
            let frame = vp
                .render(&cache, &d, 0, &view, 1.0, (700, 500), STYLE, false)
                .unwrap();
            let mut far = 0;
            for y in 1..399 {
                for x in 1..599 {
                    let a = frame.pixel(50 + x, 50 + y).unwrap();
                    let b = direct.pixel(x, y).unwrap();
                    let diff = [
                        a.red().abs_diff(b.red()),
                        a.green().abs_diff(b.green()),
                        a.blue().abs_diff(b.blue()),
                    ];
                    far = far.max(*diff.iter().max().unwrap());
                }
            }
            assert!(far <= 1, "tile {tile}: {far}");
        }
    }

    #[test]
    fn tiles_show_no_seam_at_any_rotation() {
        // A diagonal stroke across tile corners, the view turned by 0.3: the same frame as with
        // one tile for the whole canvas.
        let mut d = Drawing::new(300, 200);
        d.layers[0].strokes = strokes();
        d.layers[0].strokes.push(Line {
            points: vec![
                StrokePoint::new(10.0, 10.0, 1.0),
                StrokePoint::new(250.0, 190.0, 1.0),
            ],
            ..strokes()[0].clone()
        });
        let mut cache = LayerCache::new(300, 200);
        cache.ensure(&d);
        let mut view = ViewTransform::fitted((300.0, 200.0), (500.0, 400.0));
        view.zoom = 1.8;
        view.rotate_about((250.0, 200.0), 0.3);
        let render = |tile: u32| {
            let mut vp = Viewport::with_detail(config(tile, usize::MAX / 4));
            let f = vp
                .render(&cache, &d, 0, &view, 2.0, (1000, 800), STYLE, false)
                .cloned()
                .unwrap();
            assert_eq!(
                vp.detail_plan(&view, 2.0, (1000, 800), (300, 200))
                    .map(|p| p.step),
                Some(4)
            );
            f
        };
        let (tiled, whole) = (render(256), render(2048));
        // Every pixel on the canvas (the canvas's own border, where the outline meets the
        // paper, aside).
        let mut far = 0;
        for (i, (a, b)) in tiled
            .data()
            .chunks(4)
            .zip(whole.data().chunks(4))
            .enumerate()
        {
            let (x, y) = ((i % 1000) as f32 + 0.5, (i / 1000) as f32 + 0.5);
            let (cx, cy) = view.to_canvas((x / 2.0, y / 2.0));
            if cx < 1.0 || cy < 1.0 || cx > 299.0 || cy > 199.0 {
                continue;
            }
            far = far.max(a.iter().zip(b).map(|(p, q)| p.abs_diff(*q)).max().unwrap());
        }
        assert!(far <= 1, "{far}");
    }

    #[test]
    fn the_live_stroke_on_tiles_is_the_committed_one() {
        use crate::editor::{Editor, Tool};
        use crate::pressure::PenSample;
        for brush in BrushKind::ALL {
            let mut d = Drawing::new(400, 300);
            d.layers[0].strokes = strokes();
            let mut e = Editor::new(crate::model::Notebook::from_drawing(d), (500.0, 400.0));
            e.view.zoom = 1.8;
            e.set_tool(Tool::Brush(brush));
            e.ensure_cache();
            let size = (1000, 800);
            let mut vp = Viewport::with_detail(config(256, BUDGET));
            frame_of(&mut vp, &e, 2.0, size);
            let t0 = std::time::Instant::now();
            let pen = |p: f32| PenSample {
                pressure: p,
                tilt: None,
            };
            e.begin_stroke((120.0, 150.0), pen(0.2), t0).unwrap();
            for i in 1..=40u64 {
                let f = i as f32;
                e.extend_stroke(
                    (120.0 + f * 4.0, 150.0 + (f * 0.3).sin() * 30.0),
                    pen(0.2 + f / 60.0),
                    t0 + std::time::Duration::from_millis(6 * i),
                );
                frame_of(&mut vp, &e, 2.0, size);
            }
            let partial = frame_of(&mut vp, &e, 2.0, size);
            let mut fresh = Viewport::with_detail(config(256, BUDGET));
            let live = frame_of(&mut fresh, &e, 2.0, size);
            e.end_stroke();
            let committed = frame_of(&mut vp, &e, 2.0, size);
            assert!(
                live.data() == committed.data(),
                "{brush:?}: lifting the pen changed pixels"
            );
            // The commit reused the scratches the stroke was drawn into: the pixels of rendering
            // the drawing afresh (a channel may round one level apart where the stroke's
            // scratch was composited whole rather than by its marks' bounds).
            let mut again = Viewport::with_detail(config(256, BUDGET));
            let again = frame_of(&mut again, &e, 2.0, size);
            assert!(
                worst(&again, &committed) <= 1,
                "{brush:?}: the commit differs from a fresh render"
            );
            // Frames built from changed rectangles round a channel by one level at most.
            assert!(worst(&partial, &committed) <= 1, "{brush:?}");
        }
    }

    #[test]
    fn a_stroke_begun_before_the_tiles_wanted_it_still_shows() {
        use crate::editor::{Editor, Tool};
        use crate::pressure::PenSample;
        let d = Drawing::new(400, 300);
        let mut e = Editor::new(crate::model::Notebook::from_drawing(d), (500.0, 400.0));
        e.view.zoom = 1.8;
        e.set_tool(Tool::Brush(BrushKind::Ink));
        e.ensure_cache();
        let size = (1000, 800);
        let mut vp = Viewport::with_detail(config(256, BUDGET));
        // The last frame was zoomed out: the editor works out no committed shape.
        e.cache().set_wants_live_strokes(false);
        let blank = frame_of(&mut vp, &e, 2.0, size);
        e.cache().set_wants_live_strokes(false);
        let t0 = std::time::Instant::now();
        let pen = PenSample {
            pressure: 0.8,
            tilt: None,
        };
        e.begin_stroke((150.0, 150.0), pen, t0).unwrap();
        for i in 1..=10u64 {
            e.extend_stroke(
                (150.0 + i as f32 * 8.0, 150.0),
                pen,
                t0 + std::time::Duration::from_millis(8 * i),
            );
        }
        assert!(e.cache().live_strokes().is_empty());
        // This frame shows the stroke from the layer cache, and asks for the shape.
        let first = frame_of(&mut vp, &e, 2.0, size);
        assert!(worst(&first, &blank) > 100, "the stroke shows");
        assert!(e.cache().wants_live_strokes());
        e.extend_stroke(
            (240.0, 150.0),
            pen,
            t0 + std::time::Duration::from_millis(90),
        );
        assert!(!e.cache().live_strokes().is_empty());
        let tiles = frame_of(&mut vp, &e, 2.0, size);
        assert!(worst(&tiles, &blank) > 100, "the stroke shows on the tiles");
        e.end_stroke();
        let committed = frame_of(&mut vp, &e, 2.0, size);
        let mut fresh = Viewport::with_detail(config(256, BUDGET));
        assert!(worst(&frame_of(&mut fresh, &e, 2.0, size), &committed) <= 1);
    }

    #[test]
    fn the_scratches_of_the_stroke_being_drawn_stay_within_the_budget() {
        use crate::editor::{Editor, Tool};
        use crate::pressure::PenSample;
        let mut d = Drawing::new(400, 300);
        d.layers[0].strokes = strokes();
        let size = (1000, 800);
        let mut view = ViewTransform::fitted((400.0, 300.0), (500.0, 400.0));
        view.zoom = 1.8;
        let one = (256 + 2 * crate::detail::APRON as usize).pow(2) * 4;
        let tiles = Viewport::with_detail(config(256, BUDGET))
            .detail
            .plan(&view.to_skia(2.0), 3.6, size, (400, 300))
            .unwrap()
            .visible();
        // Room for the three sets and two scratches, not one per tile the stroke crosses.
        let budget = (3 * tiles + 2) * one;
        let mut e = Editor::new(crate::model::Notebook::from_drawing(d), (500.0, 400.0));
        e.view = view;
        e.set_tool(Tool::Brush(BrushKind::Marker));
        e.ensure_cache();
        let mut vp = Viewport::with_detail(config(256, budget));
        frame_of(&mut vp, &e, 2.0, size);
        let t0 = std::time::Instant::now();
        let pen = PenSample {
            pressure: 0.6,
            tilt: None,
        };
        e.begin_stroke((20.0, 20.0), pen, t0).unwrap();
        for i in 1..=60u64 {
            let f = i as f32;
            e.extend_stroke(
                (20.0 + f * 6.0, 20.0 + f * 4.5),
                pen,
                t0 + std::time::Duration::from_millis(6 * i),
            );
            frame_of(&mut vp, &e, 2.0, size);
            assert!(vp.detail().memory_bytes() <= budget, "at {i}");
        }
        let live = frame_of(&mut vp, &e, 2.0, size);
        e.end_stroke();
        let committed = frame_of(&mut vp, &e, 2.0, size);
        assert!(worst(&live, &committed) <= 1);
        let mut fresh = Viewport::with_detail(config(256, budget));
        assert!(worst(&frame_of(&mut fresh, &e, 2.0, size), &committed) <= 1);
    }

    #[test]
    fn tiles_follow_every_edit_like_a_fresh_view() {
        use crate::editor::Editor;
        let mut d = Drawing::new(300, 200);
        d.layers[0].strokes = strokes();
        d.layers.push(crate::model::Layer::new("Middle"));
        d.layers[1].strokes = strokes()
            .into_iter()
            .rev()
            .map(|mut s| {
                for p in &mut s.points {
                    p.y = 200.0 - p.y;
                }
                s
            })
            .collect();
        d.layers.push(crate::model::Layer::new("Top"));
        d.layers[2].opacity = 0.6;
        d.layers[2].strokes = vec![strokes()[2].clone()];
        let mut e = Editor::new(crate::model::Notebook::from_drawing(d), (500.0, 400.0));
        e.view.zoom = 1.8;
        e.set_active(1);
        let size = (1000, 800);
        let mut vp = Viewport::with_detail(config(128, BUDGET));
        let check = |vp: &mut Viewport, e: &mut Editor, what: &str| {
            e.ensure_cache();
            let kept = frame_of(vp, e, 2.0, size);
            let mut fresh = Viewport::with_detail(config(128, BUDGET));
            let new = frame_of(&mut fresh, e, 2.0, size);
            assert!(kept.data() == new.data(), "{what}");
        };
        check(&mut vp, &mut e, "first");
        let pen = crate::pressure::PenSample {
            pressure: 0.8,
            tilt: None,
        };
        let t0 = std::time::Instant::now();
        e.begin_stroke((40.0, 60.0), pen, t0).unwrap();
        e.extend_stroke(
            (200.0, 90.0),
            pen,
            t0 + std::time::Duration::from_millis(30),
        );
        e.end_stroke();
        check(&mut vp, &mut e, "a stroke added");
        e.undo();
        check(&mut vp, &mut e, "undo");
        e.set_visible(0, false);
        check(&mut vp, &mut e, "a lower layer hidden");
        e.set_active(2);
        check(&mut vp, &mut e, "another active layer");
        let page = e.add_page();
        e.set_page(page);
        check(&mut vp, &mut e, "another page");
        e.set_page(0);
        check(&mut vp, &mut e, "back to the first page");
    }

    #[test]
    fn nothing_shows_past_the_canvas_edge() {
        let mut d = Drawing::new(300, 200);
        let mut s = strokes()[0].clone();
        s.points = vec![
            StrokePoint::new(150.0, 100.0, 1.0),
            StrokePoint::new(340.0, 100.0, 1.0),
        ];
        d.layers[0].strokes = vec![s];
        let mut cache = LayerCache::new(300, 200);
        cache.ensure(&d);
        let mut view = ViewTransform::fitted((300.0, 200.0), (700.0, 500.0));
        view.zoom = 2.0;
        let mut vp = Viewport::with_detail(config(256, BUDGET));
        let frame = vp
            .render(&cache, &d, 0, &view, 1.0, (700, 500), STYLE, false)
            .unwrap();
        // The canvas spans device x 50 to 650: the stroke inside, the workspace beyond.
        let px = |x, y| {
            let c = frame.pixel(x, y).unwrap();
            [c.red(), c.green(), c.blue()]
        };
        assert_eq!(px(640, 250), [30, 40, 200]);
        assert_eq!(px(660, 250), [10, 10, 20]);
        assert_eq!(px(690, 250), [10, 10, 20]);
    }

    #[test]
    fn over_budget_the_tiles_step_down_then_give_way_to_the_cache() {
        let mut d = Drawing::new(300, 200);
        d.layers[0].strokes = strokes();
        let mut cache = LayerCache::new(300, 200);
        cache.ensure(&d);
        let mut view = ViewTransform::fitted((300.0, 200.0), (500.0, 400.0));
        view.zoom = 1.8;
        let size = (1000, 800);
        let tile = 256 + 2 * crate::detail::APRON as usize;
        let one = tile * tile * 4;
        let plan = |budget: usize| {
            Viewport::with_detail(config(256, budget))
                .detail_plan(&view, 2.0, size, (300, 200))
                .map(|p| p.step)
        };
        assert_eq!(plan(BUDGET), Some(4));
        // At step 4 the view needs 5 x 4 tiles per set; at step 3, 4 x 3.
        assert_eq!(plan(3 * 20 * one - 1), Some(3));
        assert_eq!(plan(3 * 12 * one - 1), Some(2));
        assert_eq!(plan(one), None);
        // With no room at all, the cache's buffers are shown.
        let mut vp = Viewport::with_detail(config(256, one));
        let frame = vp
            .render(&cache, &d, 0, &view, 2.0, size, STYLE, false)
            .cloned()
            .unwrap();
        assert_eq!(vp.detail().memory_bytes(), 0);
        let mut off = Viewport::with_detail(DetailConfig {
            enabled: false,
            ..config(256, BUDGET)
        });
        let cached = off
            .render(&cache, &d, 0, &view, 2.0, size, STYLE, false)
            .cloned()
            .unwrap();
        assert!(frame.data() == cached.data(), "no room: the cache");
        assert_eq!(off.detail().memory_bytes(), 0);
        // On, the same view comes from the tiles, within the budget.
        let mut on = Viewport::with_detail(config(256, BUDGET));
        on.render(&cache, &d, 0, &view, 2.0, size, STYLE, false);
        assert!(on.detail().memory_bytes() > 0 && on.detail().memory_bytes() <= BUDGET);
        // Zoomed out to one device pixel per canvas pixel or less, no tiles.
        view.zoom = 0.5;
        on.render(&cache, &d, 0, &view, 2.0, size, STYLE, false);
        assert_eq!(on.detail().memory_bytes(), 0);
    }
}
