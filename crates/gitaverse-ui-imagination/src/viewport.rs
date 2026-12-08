//! Composites the canvas into the frame the view paints: the workspace colour, the paper, the
//! layers through the view transform (pan, zoom, rotation), and the symmetry ruler. The parts
//! that do not change while a stroke is drawn (everything under and over the active layer) are
//! kept at view resolution, so a frame during a stroke costs one transformed draw of the active
//! layer and one blend of the layers above.
//!
//! Zoomed in past one device pixel per canvas pixel (above 50 % on a Retina screen, above 100 %
//! elsewhere), the layers come from [`crate::detail`]: tiles drawn from the vectors at screen
//! resolution, the stroke being drawn included. Otherwise the layer cache's three
//! canvas-resolution buffers are drawn: zoomed out, each device pixel the area average of the
//! canvas it covers ([`minify::draw_area`]), so thin lines keep their ink at any zoom; zoomed
//! in with the detail view off (`GITAVERSE_IMAGINATION_DETAIL=0`) or its tiles over their
//! budget, with bilinear filtering, nearest-neighbour only from 8 device pixels per canvas
//! pixel, where single canvas pixels are meant to show.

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
use crate::minify;
use crate::model::{Drawing, Rgb8};
use crate::raster::PixelRect;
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
    /// The device zoom of the last frame (its bits), and the zoom the view said had settled
    /// (see [`Viewport::settle`]): there the tiles are drawn at the zoom itself.
    zoom: u32,
    settled: Option<u32>,
    /// The scale of the last frame's tiles (`None`: no tiles).
    plan_scale: Option<f32>,
}

/// The filtering of the canvas-resolution buffers at `zoom` device pixels per canvas pixel, from
/// 1 on (below, they are area-averaged): bilinear, nearest-neighbour from 8 (to inspect single
/// pixels).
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

/// `t` with its translation rounded to whole pixels, when it maps one source pixel onto exactly
/// one destination pixel (a scale of 1, the view not rotated or rotated by a multiple of 90°):
/// the source is then copied pixel for pixel (drawn with `Nearest`), so its edges stay as
/// sharp as they were rendered. The image moves by less than half a pixel. `None` otherwise.
pub(crate) fn exact(t: Transform) -> Option<Transform> {
    let unit = |v: f32| (v.abs() - 1.0).abs() < 1e-4;
    let zero = |v: f32| v.abs() < 1e-4;
    let snap = |v: f32| {
        if zero(v) { 0.0 } else { v.signum() }
    };
    let aligned = (unit(t.sx) && unit(t.sy) && zero(t.kx) && zero(t.ky))
        || (zero(t.sx) && zero(t.sy) && unit(t.kx) && unit(t.ky));
    aligned.then(|| {
        Transform::from_row(
            snap(t.sx),
            snap(t.ky),
            snap(t.kx),
            snap(t.sy),
            (t.tx + 0.5).floor(),
            (t.ty + 0.5).floor(),
        )
    })
}

/// Draws a canvas-resolution buffer through `t` at `zoom` device pixels per canvas pixel into
/// `dst`, whose pixel `(0, 0)` is device pixel `origin`. Below one device pixel per canvas
/// pixel each device pixel is the area average of the canvas it covers ([`minify::draw_area`]),
/// so thin lines keep their ink at any zoom; from there pixel for pixel when `t` allows it
/// ([`exact`]), else filtered ([`quality`]).
fn draw_cache(
    dst: &mut Pixmap,
    origin: (i32, i32),
    src: &Pixmap,
    opacity: f32,
    zoom: f32,
    t: Transform,
) {
    if zoom < 1.0 {
        if let Some(all) = tiny_skia::IntRect::from_xywh(0, 0, dst.width(), dst.height()) {
            minify::draw_area(dst, origin, all, src, 1.0, t, opacity);
        }
        return;
    }
    let t = t.post_translate(-origin.0 as f32, -origin.1 as f32);
    match exact(t) {
        Some(e) => dst.draw_pixmap(
            0,
            0,
            src.as_ref(),
            &PixmapPaint {
                opacity: opacity.clamp(0.0, 1.0),
                blend_mode: BlendMode::SourceOver,
                quality: FilterQuality::Nearest,
            },
            e,
            None,
        ),
        None => dst.draw_pixmap(0, 0, src.as_ref(), &pixmap_paint(opacity, zoom), t, None),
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
        self.zoom = zoom.to_bits();
        let plan = self.detail.plan(
            &t,
            zoom,
            size,
            (drawing.width, drawing.height),
            self.settled == Some(self.zoom),
        );
        self.plan_scale = plan.as_ref().map(|p| p.scale);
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
                    draw_cache(&mut below, (0, 0), p, 1.0, zoom, t);
                }
                if let Some(p) = cache.above() {
                    draw_cache(&mut above, (0, 0), p, 1.0, zoom, t);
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
            Some((k, rev)) if k == frame_key => cache.damage_rects_since(rev),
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
        self.detail.end_frame();
        let mut damage = damage;
        if let Some(plan) = plan.as_ref().filter(|_| tiles) {
            self.detail
                .update_live(plan, cache.live_strokes(), cache.live_fixed());
            // While a stroke is drawn on the tiles, they know which of them changed: the
            // canvas-resolution change misses what only shows at screen resolution, and the
            // inside of a wide brush, behind its end, stays as it was.
            if cache.is_live()
                && let Some(d) = damage.as_mut()
            {
                let s = plan.scale;
                *d = self
                    .detail
                    .live_damage()
                    .into_iter()
                    .map(|r| PixelRect {
                        x0: (r.x0 as f32 / s).floor() as i32,
                        y0: (r.y0 as f32 / s).floor() as i32,
                        x1: (r.x1 as f32 / s).ceil() as i32,
                        y1: (r.y1 as f32 / s).ceil() as i32,
                    })
                    .collect();
            }
        }
        let detail = &self.detail;
        // The active layer through `t` into `dst`, whose pixel `(0, 0)` is device pixel
        // `origin`: its tiles, or the cache's buffer.
        let draw_active = |dst: &mut Pixmap, origin: (i32, i32)| {
            let Some(layer) = layer else {
                return;
            };
            match plan.as_ref().filter(|_| tiles) {
                Some(plan) => {
                    let shift = t.post_translate(-origin.0 as f32, -origin.1 as f32);
                    detail.draw_active(plan, dst, shift, layer.opacity, drawing);
                }
                None => {
                    if let Some(px) = cache.active_pixels() {
                        draw_cache(dst, origin, px, layer.opacity, zoom, t);
                    }
                }
            }
        };
        // The damaged device rectangles (where two overlap, the overlap is composited twice,
        // to the same pixels); many become their box.
        let damage = damage.map(|rects| {
            let mut out: Vec<tiny_skia::IntRect> = rects
                .into_iter()
                .filter_map(|rect| device_rect(rect, &t, size))
                .collect();
            if out.len() > 64 {
                let all = out.iter().copied().reduce(|o, r| {
                    tiny_skia::IntRect::from_ltrb(
                        o.x().min(r.x()),
                        o.y().min(r.y()),
                        o.right().max(r.right()),
                        o.bottom().max(r.bottom()),
                    )
                    .unwrap_or(o)
                });
                out = all.into_iter().collect();
            }
            out
        });
        match damage {
            Some(rects) if rects.is_empty() => {
                self.last_damage = Some((0, 0, 0, 0));
            }
            Some(rects) => {
                let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                for r in rects {
                    (x0, y0) = (x0.min(r.x()), y0.min(r.y()));
                    (x1, y1) = (x1.max(r.right()), y1.max(r.bottom()));
                    // The rectangle alone, in a buffer of its size, then copied into the frame.
                    let mut part = Pixmap::new(r.width(), r.height())?;
                    let shift = t.post_translate(-(r.x() as f32), -(r.y() as f32));
                    copy_area(&mut part, below, r);
                    draw_active(&mut part, (r.x(), r.y()));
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
                self.last_damage = Some((x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32));
            }
            None => {
                self.last_damage = None;
                frame.data_mut().copy_from_slice(below.data());
                draw_active(frame, (0, 0));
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
        self.detail.end_frame();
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

    /// Whether the last frame's tiles are scaled to the zoom rather than drawn at it (a power
    /// of √2 near it): the view then calls [`Viewport::settle`] once the zoom has stayed put a
    /// moment, and draws again.
    pub fn wants_settle(&self) -> bool {
        self.settled != Some(self.zoom)
            && self
                .plan_scale
                .is_some_and(|s| (s - f32::from_bits(self.zoom)).abs() > 1e-4)
    }

    /// The device zoom of the last frame, as bits (to tell [`Viewport::settle`] which zoom
    /// settled).
    pub fn zoom_bits(&self) -> u32 {
        self.zoom
    }

    /// Says the zoom `bits` (see [`Viewport::zoom_bits`]) has settled: while it stays, the
    /// tiles are drawn at the device zoom itself, pixel for pixel. Nothing when the zoom has
    /// changed since.
    pub fn settle(&mut self, bits: u32) {
        if bits == self.zoom {
            self.settled = Some(bits);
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
        let zoom = view.zoom * scale;
        self.detail.plan(
            &view.to_skia(scale),
            zoom,
            size,
            canvas,
            self.settled == Some(zoom.to_bits()),
        )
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
fn device_rect(rect: PixelRect, t: &Transform, size: (u32, u32)) -> Option<tiny_skia::IntRect> {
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

    /// The 10 %–90 % width, device pixels, of the top edge of an ink line of size 16 drawn
    /// through the canvas centre at `angle` degrees, framed at `zoom` on a Retina screen with
    /// the canvas shifted by a fraction of a device pixel.
    fn edge_at(zoom: f32, angle: f32, settled: bool) -> f32 {
        let mut d = Drawing::new(400, 300);
        let (sin, cos) = angle.to_radians().sin_cos();
        let points = (-30..=30)
            .map(|k| {
                let t = k as f32 * 4.0;
                StrokePoint::new(200.0 + t * cos, 150.0 + t * sin, 1.0)
            })
            .collect();
        d.layers[0].strokes = vec![Line {
            brush: BrushKind::Ink,
            color: Rgb8::BLACK,
            size: 16.0,
            opacity: 1.0,
            points,
            fill: None,
            dynamics: Some(crate::model::Dynamics::default_for(BrushKind::Ink)),
        }];
        let mut e =
            crate::editor::Editor::new(crate::model::Notebook::from_drawing(d), (600.0, 400.0));
        e.view.zoom = zoom;
        e.view.pan = (e.view.pan.0 + 0.37 / 2.0, e.view.pan.1 + 0.61 / 2.0);
        e.ensure_cache();
        let size = (1200, 800);
        let mut vp = Viewport::with_detail(config(256, BUDGET));
        let mut frame = frame_of(&mut vp, &e, 2.0, size);
        if settled {
            // The view says the zoom has stayed put: the tiles are drawn at it.
            assert_eq!(vp.wants_settle(), zoom != 2.0);
            vp.settle(vp.zoom_bits());
            frame = frame_of(&mut vp, &e, 2.0, size);
            assert!(!vp.wants_settle());
        }
        // Ink as alpha: how far each pixel is from the white paper.
        let mut ink = Pixmap::new(size.0, size.1).unwrap();
        for (o, i) in ink.data_mut().chunks_mut(4).zip(frame.data().chunks(4)) {
            o[3] = 255 - i[0];
        }
        // The edge's midpoint, 8 canvas pixels from the axis along the normal.
        let normal = (sin, -cos);
        let (x, y) = e
            .view
            .to_screen((200.0 + normal.0 * 8.0, 150.0 + normal.1 * 8.0));
        if angle == 0.0 && settled {
            // Drawn pixel for pixel: the edge crosses at most one pixel of each column (a width
            // measured by interpolating between pixel centres depends on where the edge falls
            // in its pixel, from 0.8 to 1.4).
            let (px, py) = ((x * 2.0) as i32, (y * 2.0) as i32);
            (px - 20..px + 20)
                .map(|col| {
                    (py - 8..py + 8)
                        .filter(|row| {
                            let ink = crate::probe::alpha(&ink, col, *row);
                            ink > 0.02 && ink < 0.98
                        })
                        .count()
                })
                .max()
                .unwrap_or(0) as f32
        } else if angle == 0.0 {
            crate::probe::edge_width(&ink, (x * 2.0, y * 2.0), normal, 4.0)
        } else {
            // An oblique edge: its profile from every pixel along it (interpolating between
            // pixel centres would widen any edge to about 1.3 pixels at 30°).
            crate::probe::edge_profile_width(&ink, (x * 2.0, y * 2.0), normal, 4.0, 40.0)
        }
    }

    #[test]
    #[allow(clippy::float_cmp, reason = "exact angles")]
    fn edges_are_sharp_on_a_retina_screen() {
        // 200 %: tiles at the device zoom, copied pixel for pixel. 180 %: tiles at 4,
        // resampled to 3.6, while the zoom moves; at 3.6 itself once it has settled (at 0°, the
        // number is the most pixels of a column the edge crosses).
        for (zoom, settled, most) in [
            (2.0, false, 1.2),
            (1.8, false, 1.7),
            (1.8, true, 1.2),
            (1.37, true, 1.2),
        ] {
            for angle in [0.0, 30.0] {
                let w = edge_at(zoom, angle, settled);
                eprintln!("edge at {zoom} (settled {settled}), {angle}°: {w}");
                assert!(w <= most, "{zoom} at {angle}°: {w}");
            }
        }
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
    fn a_pencil_going_back_over_itself_on_tiles_is_the_committed_one_at_every_sample() {
        // Engine 4's pencil builds up where it goes over itself, so the tiles' scratches (the
        // spans of settled points, kept per tile) must be continued in the stroke's order, not
        // merged. On a Retina screen at 180 %, a stroke going back and forth along one line and
        // then round a loop across it: at every sample the frame is the frame of the stroke
        // lifting the pen would commit, drawn afresh (to one level of a channel, as frames built
        // from changed rectangles round), and lifting changes no pixel (as in
        // `the_live_stroke_on_tiles_is_the_committed_one`).
        use crate::editor::{Editor, Tool};
        use crate::pressure::PenSample;
        let d = Drawing::new(400, 300);
        let mut e = Editor::new(crate::model::Notebook::from_drawing(d), (500.0, 400.0));
        e.view.zoom = 1.8;
        e.set_tool(Tool::Brush(BrushKind::Pencil));
        e.ensure_cache();
        let size = (1000, 800);
        let mut vp = Viewport::with_detail(config(256, BUDGET));
        frame_of(&mut vp, &e, 2.0, size);
        let mut path: Vec<(f32, f32)> = Vec::new();
        for leg in 0..3 {
            let (a, b) = if leg % 2 == 0 {
                (120.0, 260.0)
            } else {
                (260.0, 120.0)
            };
            for i in 0..56 {
                path.push((a + (b - a) * i as f32 / 56.0, 150.0 + 0.3 * leg as f32));
            }
        }
        for i in 0..=60 {
            let t = std::f32::consts::TAU * i as f32 / 60.0;
            path.push((215.0 + 25.0 * t.cos(), 140.0 + 25.0 * t.sin()));
        }
        let pen = |i: usize| PenSample {
            pressure: 0.5 + 0.3 * (i as f32 * 0.07).sin().abs(),
            tilt: None,
        };
        // The drawing as lifting the pen now would leave it, drawn by a fresh view.
        let committed_now = |e: &Editor| {
            let mut d = e.drawing().clone();
            d.layers[0]
                .strokes
                .extend(e.cache().live_strokes().iter().cloned());
            let mut cache = LayerCache::new(d.width, d.height);
            cache.ensure(&d);
            let mut fresh = Viewport::with_detail(config(256, BUDGET));
            fresh
                .render(&cache, &d, 0, &e.view, 2.0, size, STYLE, false)
                .cloned()
                .unwrap()
        };
        let t0 = std::time::Instant::now();
        e.begin_stroke(path[0], pen(0), t0).unwrap();
        let mut compared = 0;
        for (i, p) in path.iter().enumerate().skip(1) {
            e.extend_stroke(
                *p,
                pen(i),
                t0 + std::time::Duration::from_millis(5 * i as u64),
            );
            let live = frame_of(&mut vp, &e, 2.0, size);
            if i % 3 == 0 || i + 1 == path.len() {
                assert!(!e.cache().live_strokes().is_empty(), "sample {i}");
                let want = committed_now(&e);
                assert!(
                    worst(&live, &want) <= 1,
                    "sample {i}: the frame is not the stroke lifting the pen would commit ({})",
                    worst(&live, &want)
                );
                compared += 1;
            }
        }
        assert!(compared > 70);
        let partial = frame_of(&mut vp, &e, 2.0, size);
        let mut fresh = Viewport::with_detail(config(256, BUDGET));
        let live = frame_of(&mut fresh, &e, 2.0, size);
        e.end_stroke();
        let committed = frame_of(&mut vp, &e, 2.0, size);
        assert!(
            live.data() == committed.data(),
            "lifting the pen changed pixels"
        );
        assert!(worst(&partial, &committed) <= 1);
        assert_eq!(
            e.drawing().layers[0].strokes[0].dynamics().engine,
            crate::model::Engine::V4
        );
    }

    #[test]
    fn a_pencil_retrace_that_closes_on_tiles_is_the_committed_one_at_every_zoom() {
        // A closed engine-4 stroke judges its passes round its loop; the tiles keep the spans
        // of settled points, which the editor took before it could know the stroke would
        // close. On a Retina screen at zoom 0.6, 1 and 4 (tiles at render scales √2, the
        // coarsest, where a new pass reaches furthest, 2 and 8) and at zoom 0.5 (one device
        // pixel per canvas pixel: no tiles, the canvas buffer pixel for pixel), with symmetry
        // off and on (the stroke clear of its mirror image): a line forth and back onto its
        // start and a circle drawn twice round onto its start. At every third sample the frame
        // is the frame of the stroke lifting the pen would commit, drawn afresh (to one level
        // of a channel, as frames built from changed rectangles round), and lifting changes no
        // pixel. The editor works out that stroke only while a frame draws from the tiles
        // (`LayerCache::wants_live_strokes`), so the test asks for it before every sample.
        use crate::editor::{Editor, Tool};
        use crate::pressure::PenSample;
        let forth_and_back: Vec<(f32, f32)> = (0..=100)
            .map(|i| {
                let u = i as f32 / 50.0;
                let x = if u <= 1.0 {
                    150.0 + 40.0 * u
                } else {
                    150.0 + 40.0 * (2.0 - u)
                };
                (x, 145.0)
            })
            .collect();
        let two_laps: Vec<(f32, f32)> = (0..=200)
            .map(|i| {
                let a = std::f32::consts::TAU * i as f32 / 100.0;
                (172.0 + 15.0 * a.cos(), 155.0 + 15.0 * a.sin())
            })
            .collect();
        let pen = PenSample {
            pressure: 0.6,
            tilt: None,
        };
        let size = (1000, 800);
        for (name, path) in [("forth and back", forth_and_back), ("two laps", two_laps)] {
            for zoom in [0.5f32, 0.6, 1.0, 4.0] {
                for symmetry in [false, true] {
                    let what = format!("{name}, zoom {zoom}, symmetry {symmetry}");
                    let d = Drawing::new(400, 300);
                    let mut e =
                        Editor::new(crate::model::Notebook::from_drawing(d), (500.0, 400.0));
                    e.view.zoom = zoom;
                    e.set_tool(Tool::Brush(BrushKind::Pencil));
                    if symmetry {
                        e.toggle_symmetry();
                    }
                    e.ensure_cache();
                    let mut vp = Viewport::with_detail(config(256, BUDGET));
                    frame_of(&mut vp, &e, 2.0, size);
                    let committed_now = |e: &Editor| {
                        let mut d = e.drawing().clone();
                        d.layers[0]
                            .strokes
                            .extend(e.cache().live_strokes().iter().cloned());
                        let mut cache = LayerCache::new(d.width, d.height);
                        cache.ensure(&d);
                        let mut fresh = Viewport::with_detail(config(256, BUDGET));
                        fresh
                            .render(&cache, &d, 0, &e.view, 2.0, size, STYLE, false)
                            .cloned()
                            .unwrap()
                    };
                    let t0 = std::time::Instant::now();
                    e.begin_stroke(path[0], pen, t0).unwrap();
                    let mut compared = 0;
                    for (i, p) in path.iter().enumerate().skip(1) {
                        // The reference below needs the stroke lifting the pen would commit,
                        // which a frame without tiles (zoom 0.5) does not ask for.
                        e.cache().set_wants_live_strokes(true);
                        e.extend_stroke(
                            *p,
                            pen,
                            t0 + std::time::Duration::from_millis(5 * i as u64),
                        );
                        let live = frame_of(&mut vp, &e, 2.0, size);
                        if i % 3 == 0 || i + 1 == path.len() {
                            assert!(!e.cache().live_strokes().is_empty(), "{what}, sample {i}");
                            let want = committed_now(&e);
                            assert!(
                                worst(&live, &want) <= 1,
                                "{what}, sample {i}: the frame is not the stroke lifting the \
                                 pen would commit ({})",
                                worst(&live, &want)
                            );
                            compared += 1;
                        }
                    }
                    assert!(compared > 30, "{what}");
                    let partial = frame_of(&mut vp, &e, 2.0, size);
                    let mut fresh = Viewport::with_detail(config(256, BUDGET));
                    let live = frame_of(&mut fresh, &e, 2.0, size);
                    e.end_stroke();
                    let committed = frame_of(&mut vp, &e, 2.0, size);
                    assert!(
                        live.data() == committed.data(),
                        "{what}: lifting the pen changed pixels"
                    );
                    assert!(worst(&partial, &committed) <= 1, "{what}");
                    let strokes = &e.drawing().layers[0].strokes;
                    assert_eq!(strokes.len(), if symmetry { 2 } else { 1 }, "{what}");
                    for s in strokes {
                        assert_eq!(s.dynamics().engine, crate::model::Engine::V4, "{what}");
                        assert!(
                            crate::outline::closes(&s.points, s.size),
                            "{what}: it closes"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_tiles_keep_what_they_hold_of_a_stroke_the_stabilizer_steadies() {
        // A slow, shaky marker stroke with the averaging stabilizer: the points behind the pen
        // move until they settle. A tile's scratch holds spans of settled points only (the
        // count the editor passes, `LayerCache::live_fixed`), so it never has to give spans
        // back and stamp them again: what each tile holds only grows, frame after frame.
        use crate::editor::{Editor, Tool};
        use crate::pressure::PenSample;
        let d = Drawing::new(400, 300);
        let mut e = Editor::new(crate::model::Notebook::from_drawing(d), (500.0, 400.0));
        e.view.zoom = 1.8;
        e.set_tool(Tool::Brush(BrushKind::Marker));
        e.ensure_cache();
        let size = (1000, 800);
        let mut vp = Viewport::with_detail(config(256, BUDGET));
        frame_of(&mut vp, &e, 2.0, size);
        let t0 = std::time::Instant::now();
        let at = |i: u64| {
            let f = i as f32 * 0.5;
            let tremor = 0.4 * (f * 1.3).sin() + 0.3 * (f * 0.83 + 1.0).sin();
            (
                (60.0 + f, 150.0 + 40.0 * (f / 50.0).sin() + tremor),
                PenSample {
                    pressure: 0.6 + 0.04 * (f * 1.7).sin(),
                    tilt: None,
                },
            )
        };
        let (p, pen) = at(0);
        e.begin_stroke(p, pen, t0).unwrap();
        let mut held: Vec<std::collections::BTreeMap<(i32, i32), usize>> = Vec::new();
        let (mut fixed, mut most) = (0, 0);
        for i in 1..=500u64 {
            let (p, pen) = at(i);
            e.extend_stroke(p, pen, t0 + std::time::Duration::from_millis(5 * i));
            frame_of(&mut vp, &e, 2.0, size);
            fixed = e.cache().live_fixed();
            assert!(fixed < usize::MAX, "the averaging stabilizer");
            let now = vp.detail().live_spans_kept();
            for (k, before) in held.iter().enumerate() {
                for (id, n) in before {
                    let kept = now.get(k).and_then(|m| m.get(id)).copied();
                    assert!(
                        kept.is_some_and(|m| m >= *n),
                        "sample {i}: tile {id:?} held {n} spans, now {kept:?}"
                    );
                }
            }
            most = most.max(now.iter().flat_map(|m| m.values()).sum::<usize>());
            held = now;
        }
        // The stroke was long enough to settle, and the tiles held its spans.
        assert!(
            fixed > 100 && most > 100,
            "{fixed} fixed, {most} spans held"
        );
        let live = frame_of(&mut vp, &e, 2.0, size);
        e.end_stroke();
        let committed = frame_of(&mut vp, &e, 2.0, size);
        assert!(worst(&live, &committed) <= 1);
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
            .plan(&view.to_skia(2.0), 3.6, size, (400, 300), false)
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

    // ---------------------------------------------------------------- the zoomed-out view

    /// Black horizontal ink lines 1.4 canvas pixels thick across a white 900 × 1200 canvas,
    /// `count` of them `apart` pixels apart (so they fall at every sub-pixel height), and their
    /// canvas heights.
    fn thin_lines(count: usize, apart: f32) -> (Drawing, Vec<f32>) {
        let mut d = Drawing::new(900, 1200);
        let ys: Vec<f32> = (0..count).map(|k| 60.0 + k as f32 * apart).collect();
        for &y in &ys {
            let mut s = Line {
                brush: BrushKind::Ink,
                color: Rgb8::BLACK,
                size: 1.4,
                opacity: 1.0,
                points: (0..=40)
                    .map(|k| StrokePoint::new(60.0 + k as f32 * 19.5, y, 1.0))
                    .collect(),
                fill: None,
                dynamics: None,
            };
            s.quantize();
            d.layers[0].strokes.push(s);
        }
        (d, ys)
    }

    /// A view of a `canvas` at `zoom` turned by `angle` radians, whose canvas centre lands at
    /// device pixel `centre` of a `size` frame on a scale-1 screen.
    fn view_at(
        canvas: (u32, u32),
        zoom: f32,
        angle: f32,
        size: (u32, u32),
        centre: (f32, f32),
    ) -> ViewTransform {
        let mut v = ViewTransform::fitted(
            (canvas.0 as f32, canvas.1 as f32),
            (size.0 as f32, size.1 as f32),
        );
        v.zoom = zoom;
        v.rotation = angle;
        v.pan = (
            centre.0 - size.0 as f32 * 0.5,
            centre.1 - size.1 as f32 * 0.5,
        );
        v
    }

    /// How dark a pixel of black ink on white paper is, 0 to 1.
    fn dark(p: &Pixmap, x: u32, y: u32) -> f32 {
        1.0 - f32::from(
            p.pixel(x, y)
                .map_or(255, tiny_skia::PremultipliedColorU8::red),
        ) / 255.0
    }

    #[test]
    fn a_thin_line_keeps_its_ink_zoomed_out_at_every_height() {
        let (d, ys) = thin_lines(30, 37.3);
        let mut cache = LayerCache::new(900, 1200);
        cache.ensure(&d);
        let canvas = cache.flatten_full(&d).unwrap();
        // Each line's ink per canvas column (its width), from the canvas itself.
        let ink: Vec<f32> = ys
            .iter()
            .map(|&y| {
                let rows = (y - 12.0) as u32..(y + 13.0) as u32;
                (300..600)
                    .map(|x| rows.clone().map(|r| dark(&canvas, x, r)).sum::<f32>())
                    .sum::<f32>()
                    / 300.0
            })
            .collect();
        assert!(ink.iter().all(|&w| (1.2..1.6).contains(&w)), "{ink:?}");
        let size = (1000, 1000);
        for zoom in [0.8_f32, 0.6, 0.43, 0.3, 0.25, 0.17] {
            // The canvas's corner at a fractional device pixel.
            let centre = (500.3 + (450.0 * zoom) % 1.0, 500.6);
            let view = view_at((900, 1200), zoom, 0.0, size, centre);
            let mut vp = Viewport::default();
            let frame = vp
                .render(&cache, &d, 0, &view, 1.0, size, STYLE, false)
                .cloned()
                .unwrap();
            let to = |p: (f32, f32)| view.to_screen(p);
            let (mut worst, mut gone) = (0.0_f32, 0);
            for (k, &y) in ys.iter().enumerate() {
                // Every device row that holds some of the canvas within 12 pixels of the line.
                let (top, bottom) = (to((0.0, y - 12.0)).1, to((0.0, y + 12.0)).1);
                let (left, right) = (to((300.0, y)).0, to((600.0, y)).0);
                let rows = top.floor() as u32..bottom.ceil() as u32;
                let cols = left.ceil() as u32..right.floor() as u32;
                assert!(
                    rows.end < size.1 && cols.end < size.0,
                    "the line is in the frame"
                );
                let n = cols.len() as f32;
                let got = cols
                    .map(|x| rows.clone().map(|r| dark(&frame, x, r)).sum::<f32>())
                    .sum::<f32>()
                    / n;
                let want = ink[k] * zoom;
                worst = worst.max((got / want - 1.0).abs());
                gone += usize::from(got < 0.5 * want);
            }
            assert_eq!(gone, 0, "zoom {zoom}: lines lost");
            assert!(worst <= 0.03, "zoom {zoom}: a line's ink is off by {worst}");
        }
    }

    #[test]
    fn a_turned_view_zoomed_out_keeps_each_lines_ink() {
        let (d, ys) = thin_lines(80, 13.173);
        let mut cache = LayerCache::new(900, 1200);
        cache.ensure(&d);
        let canvas = cache.flatten_full(&d).unwrap();
        let width = |y: f32| {
            let rows = (y - 6.0) as u32..(y + 7.0) as u32;
            (300..600)
                .map(|x| rows.clone().map(|r| dark(&canvas, x, r)).sum::<f32>())
                .sum::<f32>()
                / 300.0
        };
        let size = (800, 800);
        for (zoom, angle) in [(0.43_f32, 0.3_f32), (0.25, 1.1), (0.6, -0.7)] {
            let view = view_at((900, 1200), zoom, angle, size, (400.2, 400.7));
            let mut vp = Viewport::default();
            let frame = vp
                .render(&cache, &d, 0, &view, 1.0, size, STYLE, false)
                .cloned()
                .unwrap();
            // Every device pixel whose centre falls in a line's band (±6 canvas pixels) and
            // over its middle (canvas x 300 to 600) counts towards that line.
            let mut got = vec![0.0_f32; ys.len()];
            for y in 0..size.1 {
                for x in 0..size.0 {
                    let (cx, cy) = view.to_canvas((x as f32 + 0.5, y as f32 + 0.5));
                    if !(300.0..600.0).contains(&cx) {
                        continue;
                    }
                    let k = ((cy - 60.0) / 13.173).round();
                    let Some(&ly) = ys.get(k as usize).filter(|_| k >= 0.0) else {
                        continue;
                    };
                    if (cy - ly).abs() <= 6.0 {
                        got[k as usize] += dark(&frame, x, y);
                    }
                }
            }
            for (k, &y) in ys.iter().enumerate() {
                // The band covers 300 canvas pixels of the line: 300 × zoom device pixels of
                // length, each holding the line's width × zoom.
                let want = width(y) * 300.0 * zoom * zoom;
                let off = (got[k] / want - 1.0).abs();
                assert!(
                    off <= 0.05,
                    "zoom {zoom}, angle {angle}, line {k}: off by {off}"
                );
            }
        }
    }

    #[test]
    fn zoomed_out_frames_are_deterministic_and_their_rectangles_match_the_whole() {
        use crate::editor::{Editor, Tool};
        use crate::pressure::PenSample;
        for angle in [0.0, 0.3] {
            let mut drawing = Drawing::new(400, 300);
            drawing.layers[0].strokes = strokes();
            drawing.layers.push(crate::model::Layer::new("Top"));
            let notebook = crate::model::Notebook::from_drawing(drawing);
            let mut editor = Editor::new(notebook, (300.0, 200.0));
            editor.view.zoom = 0.43;
            editor.view.rotation = angle;
            editor.view.pan = (0.37, -0.21);
            editor.set_active(1);
            editor.set_tool(Tool::Brush(BrushKind::Ink));
            editor.ensure_cache();
            let size = (300, 200);
            let mut vp = Viewport::default();
            let first = frame_of(&mut vp, &editor, 1.0, size);
            let mut other = Viewport::default();
            let second = frame_of(&mut other, &editor, 1.0, size);
            assert!(first.data() == second.data(), "two fresh frames differ");
            let pen = PenSample {
                pressure: 0.8,
                tilt: None,
            };
            let t0 = std::time::Instant::now();
            editor.begin_stroke((80.0, 90.0), pen, t0).unwrap();
            for i in 1..=30u64 {
                let along = i as f32;
                editor.extend_stroke(
                    (80.0 + along * 7.0, 90.0 + (along * 0.4).sin() * 40.0),
                    pen,
                    t0 + std::time::Duration::from_millis(6 * i),
                );
                frame_of(&mut vp, &editor, 1.0, size);
                let (_, _, width, height) = vp.last_damage().expect("a rectangle");
                assert!(
                    width < size.0 && height < size.1,
                    "only the stroke's rectangle"
                );
            }
            let partial = frame_of(&mut vp, &editor, 1.0, size);
            let mut fresh = Viewport::default();
            let whole = frame_of(&mut fresh, &editor, 1.0, size);
            if angle == 0.0 {
                // Unturned, a device pixel is averaged from its own footprint whatever
                // rectangle it is drawn in.
                assert!(
                    partial.data() == whole.data(),
                    "a rectangle differs from the whole"
                );
            } else {
                // Turned, the rectangle goes through a translated copy of the transform.
                assert!(worst(&partial, &whole) <= 1);
            }
        }
    }

    #[test]
    fn the_live_stroke_zoomed_out_is_the_committed_one() {
        use crate::editor::{Editor, Tool};
        use crate::pressure::PenSample;
        for (zoom, angle) in [(0.43, 0.0), (0.3, 0.5)] {
            for brush in BrushKind::ALL {
                let mut d = Drawing::new(400, 300);
                d.layers[0].strokes = strokes();
                let mut e = Editor::new(crate::model::Notebook::from_drawing(d), (250.0, 200.0));
                e.view.zoom = zoom;
                e.view.rotation = angle;
                e.set_tool(Tool::Brush(brush));
                e.ensure_cache();
                let size = (250, 200);
                let mut vp = Viewport::default();
                frame_of(&mut vp, &e, 1.0, size);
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
                    frame_of(&mut vp, &e, 1.0, size);
                }
                let partial = frame_of(&mut vp, &e, 1.0, size);
                let mut fresh = Viewport::default();
                let live = frame_of(&mut fresh, &e, 1.0, size);
                e.end_stroke();
                let committed = frame_of(&mut vp, &e, 1.0, size);
                assert!(
                    live.data() == committed.data(),
                    "{brush:?} at {zoom}, {angle}: lifting the pen changed pixels"
                );
                // The frames built from the stroke's rectangles: the same pixels unturned, a
                // channel one level apart at most turned (see the test above).
                let most = u8::from(angle != 0.0);
                assert!(
                    worst(&partial, &committed) <= most,
                    "{brush:?} at {zoom}, {angle}"
                );
            }
        }
    }
}
