//! Minification: pictures shrunk by area averaging, so thin lines keep their ink.
//!
//! Drawing a canvas-resolution buffer smaller through a bilinear filter reads only the four
//! source pixels nearest each destination pixel's centre. Below half size that skips source
//! pixels altogether: a line thinner than the gap between two samples shows where it happens
//! to fall on one and vanishes between them (at a fifth of the size, a 1.4 px line vanished at
//! 33 of 60 heights and its ink came back only every fifth canvas pixel). Here every
//! destination pixel is instead the mean of the source area it covers, the pixels at the edge
//! of that area weighted by how much of them it covers. A line keeps its ink however it falls
//! on the pixel grid: a horizontal line's ink in each destination column is its width times
//! the scale, at every sub-pixel height.
//!
//! The map from source to destination is axis-aligned ([`Axis`] per axis, a negative scale
//! for a flipped axis). The work is separable: for each destination row the source rows its
//! footprint covers are summed with their weights, then each destination pixel sums the
//! columns its footprint covers, all in `f32` in a fixed order, so a pixel's value depends only
//! on its own footprint and a rectangle of the destination computed alone is the same as that
//! rectangle of the whole. The source comes row by row through [`Rows`], so a composite of
//! several buffers ([`crate::cache::LayerCache::flatten_scaled`]) is averaged band by band
//! without being built at full size.
//!
//! [`draw_area`] draws a buffer through a view transform: axis-aligned (unrotated, or turned by
//! 180°) straight from the source; rotated, area-averaged first onto a canvas-aligned grid at
//! the transform's scale and then drawn through the rotation at one destination pixel per
//! grid pixel with bilinear filtering, which keeps the ink as it does at 100 %.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    reason = "pixel coordinates of a canvas or frame of at most 8192 × 8192 pixels"
)]

use std::ops::Range;

use tiny_skia::{BlendMode, FilterQuality, IntRect, Pixmap, PixmapPaint, Point, Transform};

/// One axis of an axis-aligned map from source pixels to destination pixels:
/// `destination = source × scale + offset` (coordinates of pixel edges, so source pixel `x`
/// covers `x .. x + 1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Axis {
    /// Destination pixels per source pixel (negative: the axis is flipped).
    pub scale: f64,
    /// Where source coordinate 0 lands, in destination pixels.
    pub offset: f64,
}

impl Axis {
    /// The map that shrinks `from` source pixels onto `to` destination pixels.
    pub fn fit(from: u32, to: u32) -> Self {
        Self {
            scale: f64::from(to) / f64::from(from.max(1)),
            offset: 0.0,
        }
    }
}

/// For each destination index of a range, the source pixels its footprint covers (only those
/// inside the source) and the share of the footprint each covers.
#[derive(Debug, Default)]
struct Footprints {
    /// The first source pixel of each destination index.
    first: Vec<u32>,
    /// Where each destination index's weights start in `weight` (one more entry than indices).
    start: Vec<usize>,
    weight: Vec<f32>,
}

impl Footprints {
    /// The footprints of destination indices `dst` through `axis` over a source of `len`
    /// pixels. A destination pixel partly outside the source keeps only the share inside it,
    /// so it is partly transparent.
    fn new(axis: Axis, dst: Range<i64>, len: u32) -> Self {
        let count = usize::try_from(dst.end - dst.start).unwrap_or(0);
        let mut out = Self {
            first: Vec::with_capacity(count),
            start: Vec::with_capacity(count + 1),
            weight: Vec::new(),
        };
        out.start.push(0);
        let len = f64::from(len);
        for i in dst {
            let a = (i as f64 - axis.offset) / axis.scale;
            let b = (i as f64 + 1.0 - axis.offset) / axis.scale;
            let (lo, hi) = (a.min(b), a.max(b));
            let span = hi - lo;
            let from = lo.max(0.0).floor();
            let to = hi.min(len).ceil();
            let mut first = None;
            if span > 0.0 && span.is_finite() {
                let mut x = from;
                while x < to {
                    let share = (hi.min(x + 1.0) - lo.max(x)) / span;
                    if share > 0.0 {
                        first.get_or_insert(x as u32);
                        out.weight.push(share as f32);
                    } else if first.is_some() {
                        break;
                    }
                    x += 1.0;
                }
            }
            out.first.push(first.unwrap_or(0));
            out.start.push(out.weight.len());
        }
        out
    }

    /// The first source pixel and the weights of destination index `k` of the range.
    fn get(&self, k: usize) -> (u32, &[f32]) {
        let (Some(&first), Some(&a), Some(&b)) =
            (self.first.get(k), self.start.get(k), self.start.get(k + 1))
        else {
            return (0, &[]);
        };
        (first, self.weight.get(a..b).unwrap_or(&[]))
    }

    /// The source pixels any footprint covers, `None` when none covers any.
    fn span(&self) -> Option<Range<u32>> {
        let mut lo = u32::MAX;
        let mut hi = 0;
        for k in 0..self.first.len() {
            let (first, w) = self.get(k);
            if !w.is_empty() {
                lo = lo.min(first);
                hi = hi.max(first + w.len() as u32);
            }
        }
        (lo < hi).then_some(lo..hi)
    }
}

/// A source of premultiplied RGBA pixels read a band of rows at a time.
pub trait Rows {
    /// The source's width and height in pixels.
    fn size(&self) -> (u32, u32);
    /// Rows `y .. y + n` (each `width × 4` bytes, one after another); `n` is at least 1 and
    /// `y + n` at most the height.
    fn rows(&mut self, y: u32, n: u32) -> &[u8];
}

/// A pixmap read as [`Rows`].
#[derive(Debug, Clone, Copy)]
pub struct PixmapRows<'a>(pub &'a Pixmap);

impl Rows for PixmapRows<'_> {
    fn size(&self) -> (u32, u32) {
        (self.0.width(), self.0.height())
    }

    fn rows(&mut self, y: u32, n: u32) -> &[u8] {
        let stride = self.0.width() as usize * 4;
        let from = y as usize * stride;
        let to = (y as usize + n as usize) * stride;
        self.0.data().get(from..to).unwrap_or(&[])
    }
}

/// Composites the area average of `src` over `dst` at `opacity` (source-over). Pixel `(i, j)`
/// of `dst` is destination pixel `(i + origin.0, j + origin.1)` of the map `x`, `y`; only the
/// pixels of `dst` inside `clip` (in `dst`'s own coordinates) are written. Destination pixels
/// whose footprint misses the source are left as they are.
pub fn average_over(
    dst: &mut Pixmap,
    origin: (i32, i32),
    clip: IntRect,
    src: &mut impl Rows,
    x: Axis,
    y: Axis,
    opacity: f32,
) {
    let Some(clip) =
        IntRect::from_xywh(0, 0, dst.width(), dst.height()).and_then(|all| clip.intersect(&all))
    else {
        return;
    };
    let (sw, sh) = src.size();
    let cols = Footprints::new(
        x,
        i64::from(origin.0) + i64::from(clip.x())..i64::from(origin.0) + i64::from(clip.right()),
        sw,
    );
    let rows = Footprints::new(
        y,
        i64::from(origin.1) + i64::from(clip.y())..i64::from(origin.1) + i64::from(clip.bottom()),
        sh,
    );
    let Some(span) = cols.span() else {
        return;
    };
    let opacity = opacity.clamp(0.0, 1.0);
    let x0 = span.start as usize;
    let width = (span.end - span.start) as usize;
    let stride = sw as usize * 4;
    let mut sum = vec![0.0_f32; width * 4];
    let dst_stride = dst.width() as usize * 4;
    for k in 0..clip.height() as usize {
        let (first, wy) = rows.get(k);
        if wy.is_empty() {
            continue;
        }
        sum.fill(0.0);
        let band = src.rows(first, wy.len() as u32);
        for (r, &w) in wy.iter().enumerate() {
            let at = r * stride + x0 * 4;
            let Some(row) = band.get(at..at + width * 4) else {
                continue;
            };
            for (s, &b) in sum.iter_mut().zip(row) {
                *s += w * f32::from(b);
            }
        }
        let j = clip.y() as usize + k;
        let line = dst_stride * j;
        let data = dst.data_mut();
        for m in 0..clip.width() as usize {
            let (first, wx) = cols.get(m);
            if wx.is_empty() {
                continue;
            }
            let mut acc = [0.0_f32; 4];
            let base = (first as usize - x0) * 4;
            for (q, &w) in wx.iter().enumerate() {
                let at = base + q * 4;
                if let Some(px) = sum.get(at..at + 4) {
                    for c in 0..4 {
                        acc[c] += w * px[c];
                    }
                }
            }
            let at = line + (clip.x() as usize + m) * 4;
            if let Some(px) = data.get_mut(at..at + 4) {
                blend(px, acc, opacity);
            }
        }
    }
}

/// `src` (premultiplied, 0 to 255 per channel) at `opacity` over the premultiplied pixel `dst`,
/// rounded to the nearest level.
fn blend(dst: &mut [u8], src: [f32; 4], opacity: f32) {
    let a = src[3] * opacity;
    if a <= 0.0 && src.iter().all(|&c| c <= 0.0) {
        return;
    }
    let keep = 1.0 - (a / 255.0).clamp(0.0, 1.0);
    let level = |v: f32| (v + 0.5).floor().clamp(0.0, 255.0) as u8;
    let out_a = level(a + f32::from(dst[3]) * keep);
    for c in 0..3 {
        dst[c] = level(src[c] * opacity + f32::from(dst[c]) * keep).min(out_a);
    }
    dst[3] = out_a;
}

/// `x / 255` rounded to the nearest integer, for `x` up to 255 × 255.
fn div255(x: u32) -> u32 {
    (x + 128 + ((x + 128) >> 8)) >> 8
}

/// Composites the premultiplied RGBA pixels `src` at `opacity` over `dst` (source-over, the
/// same number of pixels), in integers rounded to the nearest level. Transparent source
/// pixels are skipped, so a mostly empty layer costs little more than reading it.
pub(crate) fn over(dst: &mut [u8], src: &[u8], opacity: f32) {
    let o = (opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
    if o == 0 {
        return;
    }
    for (d, s) in dst
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.as_chunks::<4>().0)
    {
        if s[3] == 0 {
            continue;
        }
        let s = if o == 255 {
            if s[3] == 255 {
                *d = *s;
                continue;
            }
            s.map(u32::from)
        } else {
            s.map(|c| div255(u32::from(c) * o))
        };
        let keep = 255 - s[3];
        for c in 0..4 {
            d[c] = (s[c] + div255(u32::from(d[c]) * keep)).min(255) as u8;
        }
    }
}

/// `src` shrunk to `width` × `height` by area averaging (each destination pixel the mean of the
/// source area it covers), `None` when a size is zero. Shrinking a picture to a thumbnail this
/// way keeps every line's ink, where a bilinear filter skips the pixels between its samples.
pub fn shrink(src: &Pixmap, width: u32, height: u32) -> Option<Pixmap> {
    let mut out = Pixmap::new(width, height)?;
    let clip = IntRect::from_xywh(0, 0, width, height)?;
    average_over(
        &mut out,
        (0, 0),
        clip,
        &mut PixmapRows(src),
        Axis::fit(src.width(), width),
        Axis::fit(src.height(), height),
        1.0,
    );
    Some(out)
}

/// The two axes of `t` when it maps each axis onto itself (no rotation, or a turn of 180°),
/// `None` otherwise.
fn axis_aligned(t: &Transform) -> Option<(Axis, Axis)> {
    let small = |v: f32, of: f32| v.abs() <= 1e-6 * of.abs().max(1e-6);
    (small(t.kx, t.sx) && small(t.ky, t.sy) && t.sx != 0.0 && t.sy != 0.0).then(|| {
        (
            Axis {
                scale: f64::from(t.sx),
                offset: f64::from(t.tx),
            },
            Axis {
                scale: f64::from(t.sy),
                offset: f64::from(t.ty),
            },
        )
    })
}

/// Composites `src` (a canvas-resolution buffer, `src_scale` canvas pixels per source pixel
/// along each axis) at `opacity` over `dst`, whose pixel `(i, j)` is device pixel
/// `(i + origin.0, j + origin.1)` of the view transform `t` (canvas to device pixels), each
/// device pixel the area average of what it covers. Only the pixels of `dst` inside `clip`
/// are written.
///
/// Axis-aligned views are averaged straight into the destination. A rotated view is averaged
/// onto a canvas-aligned grid at the transform's scale (the part of it the clip shows, plus two
/// device pixels for the filter) and that grid is drawn through the rotation with bilinear
/// filtering, at one destination pixel per grid pixel.
pub fn draw_area(
    dst: &mut Pixmap,
    origin: (i32, i32),
    clip: IntRect,
    src: &Pixmap,
    src_scale: f32,
    t: Transform,
    opacity: f32,
) {
    // Source pixels to device pixels.
    let t = t.pre_scale(src_scale, src_scale);
    if let Some((x, y)) = axis_aligned(&t) {
        average_over(dst, origin, clip, &mut PixmapRows(src), x, y, opacity);
        return;
    }
    let scale = t.get_scale();
    let s = f64::from(scale.0.max(scale.1));
    let Some(inverse) = t.invert() else {
        return;
    };
    // The source area the clip shows (with a device pixel more for the bilinear filter), on a
    // grid of `s` cells per source pixel, aligned with the source.
    let (x0, y0) = ((clip.x() + origin.0) as f32, (clip.y() + origin.1) as f32);
    let (x1, y1) = (
        (clip.right() + origin.0) as f32,
        (clip.bottom() + origin.1) as f32,
    );
    let mut corners = [
        Point::from_xy(x0 - 2.0, y0 - 2.0),
        Point::from_xy(x1 + 2.0, y0 - 2.0),
        Point::from_xy(x0 - 2.0, y1 + 2.0),
        Point::from_xy(x1 + 2.0, y1 + 2.0),
    ];
    inverse.map_points(&mut corners);
    let (mut lo, mut hi) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
    for p in corners {
        lo = (lo.0.min(f64::from(p.x)), lo.1.min(f64::from(p.y)));
        hi = (hi.0.max(f64::from(p.x)), hi.1.max(f64::from(p.y)));
    }
    let limit = (
        (f64::from(src.width()) * s).ceil(),
        (f64::from(src.height()) * s).ceil(),
    );
    let gx0 = (lo.0 * s).floor().clamp(0.0, limit.0);
    let gy0 = (lo.1 * s).floor().clamp(0.0, limit.1);
    let gx1 = (hi.0 * s).ceil().clamp(0.0, limit.0);
    let gy1 = (hi.1 * s).ceil().clamp(0.0, limit.1);
    let (gw, gh) = ((gx1 - gx0) as u32, (gy1 - gy0) as u32);
    let (Some(mut grid), Some(all)) = (Pixmap::new(gw, gh), IntRect::from_xywh(0, 0, gw, gh))
    else {
        return;
    };
    let along = Axis {
        scale: s,
        offset: 0.0,
    };
    average_over(
        &mut grid,
        (gx0 as i32, gy0 as i32),
        all,
        &mut PixmapRows(src),
        along,
        along,
        1.0,
    );
    // Grid pixels to the pixels of `dst`.
    let place = t
        .pre_scale((1.0 / s) as f32, (1.0 / s) as f32)
        .pre_translate(gx0 as f32, gy0 as f32)
        .post_translate(-origin.0 as f32, -origin.1 as f32);
    let paint = PixmapPaint {
        opacity: opacity.clamp(0.0, 1.0),
        blend_mode: BlendMode::SourceOver,
        quality: FilterQuality::Bilinear,
    };
    let Some(mask) = clip_mask(dst, clip) else {
        dst.draw_pixmap(0, 0, grid.as_ref(), &paint, place, None);
        return;
    };
    dst.draw_pixmap(0, 0, grid.as_ref(), &paint, place, Some(&mask));
}

/// A mask of `clip` in `dst`, `None` when the clip is all of `dst`.
fn clip_mask(dst: &Pixmap, clip: IntRect) -> Option<tiny_skia::Mask> {
    if clip.x() == 0
        && clip.y() == 0
        && clip.width() == dst.width()
        && clip.height() == dst.height()
    {
        return None;
    }
    let mut mask = tiny_skia::Mask::new(dst.width(), dst.height())?;
    let path = tiny_skia::PathBuilder::from_rect(clip.to_rect());
    mask.fill_path(
        &path,
        tiny_skia::FillRule::Winding,
        false,
        Transform::identity(),
    );
    Some(mask)
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    reason = "test data"
)]
mod tests {
    use super::*;

    /// A white picture with a horizontal black line `width` pixels thick whose top is at `top`
    /// (drawn with exact coverage, as the stroke renderer draws a thin line).
    fn line(columns: u32, rows: u32, top: f32, width: f32) -> Pixmap {
        let mut pic = Pixmap::new(columns, rows).unwrap();
        for row in 0..rows {
            let (upper, lower) = (row as f32, row as f32 + 1.0);
            let ink = (lower.min(top + width) - upper.max(top)).clamp(0.0, 1.0);
            let level = (255.0 * (1.0 - ink)).round() as u8;
            for column in 0..columns {
                let at = ((row * columns + column) * 4) as usize;
                pic.data_mut()[at..at + 4].copy_from_slice(&[level, level, level, 255]);
            }
        }
        pic
    }

    /// Each column's ink (darkness summed down the column, in pixels), averaged over columns.
    fn ink(p: &Pixmap) -> f32 {
        let (w, h) = (p.width(), p.height());
        let mut total = 0.0;
        for y in 0..h {
            for x in 0..w {
                total += 1.0 - f32::from(p.pixel(x, y).unwrap().red()) / 255.0;
            }
        }
        total / w as f32
    }

    #[test]
    fn a_thin_line_keeps_its_ink_at_every_height_and_scale() {
        for (scale, w) in [
            (0.2_f32, 1.4_f32),
            (0.43, 1.4),
            (0.25, 2.0),
            (0.6, 0.8),
            (0.13, 3.0),
        ] {
            for k in 0..40 {
                let top = 50.0 + k as f32 * 0.37;
                let src = line(120, 140, top, w);
                let (dw, dh) = (
                    (120.0 * scale).round() as u32,
                    (140.0 * scale).round() as u32,
                );
                let out = shrink(&src, dw, dh).unwrap();
                let want = w * dh as f32 / 140.0;
                let got = ink(&out);
                assert!(
                    (got - want).abs() <= 0.02 * want + 2.0 * dh as f32 / 255.0,
                    "scale {scale}, width {w}, top {top}: ink {got} against {want}"
                );
            }
        }
    }

    #[test]
    fn a_part_is_the_same_as_that_part_of_the_whole() {
        let src = line(300, 200, 77.3, 1.6);
        let t = Transform::from_row(0.37, 0.0, 0.0, 0.37, 13.6, 7.2);
        let mut whole = Pixmap::new(140, 90).unwrap();
        whole.fill(tiny_skia::Color::from_rgba8(20, 20, 30, 255));
        let mut part = whole.clone();
        draw_area(
            &mut whole,
            (0, 0),
            IntRect::from_xywh(0, 0, 140, 90).unwrap(),
            &src,
            1.0,
            t,
            0.8,
        );
        // The rectangle 30..70 × 20..50 alone, in a buffer of its own.
        let mut alone = Pixmap::new(40, 30).unwrap();
        alone.fill(tiny_skia::Color::from_rgba8(20, 20, 30, 255));
        draw_area(
            &mut alone,
            (30, 20),
            IntRect::from_xywh(0, 0, 40, 30).unwrap(),
            &src,
            1.0,
            t,
            0.8,
        );
        draw_area(
            &mut part,
            (0, 0),
            IntRect::from_xywh(30, 20, 40, 30).unwrap(),
            &src,
            1.0,
            t,
            0.8,
        );
        for y in 0..30 {
            for x in 0..40 {
                assert_eq!(alone.pixel(x, y), whole.pixel(x + 30, y + 20), "{x}, {y}");
                assert_eq!(part.pixel(x + 30, y + 20), whole.pixel(x + 30, y + 20));
            }
        }
        // Outside the clip nothing changed.
        assert_eq!(
            part.pixel(5, 5),
            Some(tiny_skia::ColorU8::from_rgba(20, 20, 30, 255).premultiply())
        );
    }

    #[test]
    fn a_level_source_covers_the_canvas_like_a_full_one() {
        // A buffer at half resolution (2 canvas pixels per pixel) drawn at a quarter of the
        // canvas size is the full buffer's area average at the same size.
        let full = line(200, 160, 61.0, 4.0);
        let half = shrink(&full, 100, 80).unwrap();
        let t = Transform::from_scale(0.25, 0.25);
        let clip = IntRect::from_xywh(0, 0, 50, 40).unwrap();
        let mut a = Pixmap::new(50, 40).unwrap();
        let mut b = Pixmap::new(50, 40).unwrap();
        draw_area(&mut a, (0, 0), clip, &full, 1.0, t, 1.0);
        draw_area(&mut b, (0, 0), clip, &half, 2.0, t, 1.0);
        let worst = a
            .data()
            .iter()
            .zip(b.data())
            .map(|(p, q)| p.abs_diff(*q))
            .max()
            .unwrap();
        assert!(worst <= 1, "{worst}");
    }
}
