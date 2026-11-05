//! The paint bucket (G): a scanline flood fill over the colours the fill samples, stored as a
//! [`FillRegion`] (run lengths over a bounding box) in the vector format.
//!
//! The fill starts at the clicked pixel and spreads to the 4-connected pixels whose colour is
//! within the tolerance of the seed's: the largest difference of the four premultiplied
//! channels, as a fraction of 255. It samples the active layer alone (its transparent pixels
//! are one colour, so a fill inside an outline drawn on the layer stays inside it) or the
//! visible layers composited.
//!
//! **Anti-aliased edges.** A line's soft edge is neither the paper's colour nor the line's, so a
//! fill that stopped at the tolerance would leave a pale halo between itself and the line. The
//! region therefore grows by [`EDGE_GROW`] pixel into the pixels it stopped at: the fill tucks
//! under the edge (it is painted over it, on the same layer) and no halo shows.
//!
//! **Memory.** The visited pixels are a bit set (one bit per canvas pixel: 512 KiB for
//! 2560 × 1600), grown into a second one; the scanline stack holds one entry per run of
//! pixels, not per pixel. A whole-canvas fill is stored as two numbers.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixel coordinates are below the canvas side (at most 8192); the tolerance is \
              clamped to 0..=1 before it is scaled to 0..=255"
)]

use tiny_skia::Pixmap;

use crate::model::FillRegion;

/// How far a fill grows past the pixels within its tolerance (the anti-aliased edge).
pub const EDGE_GROW: u32 = 1;
/// The default tolerance of the paint bucket.
pub const DEFAULT_TOLERANCE: f32 = 0.2;

/// One bit per pixel of a `width` × `height` canvas.
#[derive(Debug, Clone)]
pub struct BitMask {
    width: u32,
    height: u32,
    bits: Vec<u64>,
}

impl BitMask {
    /// An empty mask.
    pub fn new(width: u32, height: u32) -> Self {
        let n = (width as usize * height as usize).div_ceil(64);
        Self {
            width,
            height,
            bits: vec![0; n],
        }
    }

    fn index(&self, x: u32, y: u32) -> usize {
        y as usize * self.width as usize + x as usize
    }

    /// Whether pixel `(x, y)` is set.
    pub fn get(&self, x: u32, y: u32) -> bool {
        let i = self.index(x, y);
        self.bits[i / 64] >> (i % 64) & 1 == 1
    }

    /// Sets pixel `(x, y)`.
    pub fn set(&mut self, x: u32, y: u32) {
        let i = self.index(x, y);
        self.bits[i / 64] |= 1 << (i % 64);
    }

    /// The bytes the mask holds.
    pub fn heap_bytes(&self) -> usize {
        self.bits.capacity() * size_of::<u64>()
    }
}

/// The bounding box of the set pixels: `(x0, y0, x1, y1)`, exclusive ends.
type Bounds = (u32, u32, u32, u32);

fn grow_bounds(b: Bounds, x: u32, y: u32) -> Bounds {
    (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1))
}

/// The premultiplied RGBA of every pixel of `src`, as `u32`s.
fn pixel(data: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = (y as usize * width as usize + x as usize) * 4;
    [data[i], data[i + 1], data[i + 2], data[i + 3]]
}

fn within(a: [u8; 4], b: [u8; 4], tol: u8) -> bool {
    a.iter().zip(b).all(|(p, q)| p.abs_diff(q) <= tol)
}

/// The pixels a fill at `seed` paints in `src` with `tolerance` (0 to 1), grown by `grow`
/// pixels; `None` when the seed is outside the canvas.
pub fn flood(src: &Pixmap, seed: (u32, u32), tolerance: f32, grow: u32) -> Option<FillRegion> {
    let (w, h) = (src.width(), src.height());
    if seed.0 >= w || seed.1 >= h {
        return None;
    }
    let data = src.data();
    let target = pixel(data, w, seed.0, seed.1);
    let tol = (tolerance.clamp(0.0, 1.0) * 255.0).round() as u8;
    let matches = |x: u32, y: u32| within(pixel(data, w, x, y), target, tol);
    let mut filled = BitMask::new(w, h);
    let mut bounds: Bounds = (seed.0, seed.1, seed.0 + 1, seed.1 + 1);
    // Scanline fill: each entry is a pixel to grow a horizontal run from.
    let mut stack = vec![seed];
    while let Some((x, y)) = stack.pop() {
        if filled.get(x, y) || !matches(x, y) {
            continue;
        }
        let mut x0 = x;
        while x0 > 0 && !filled.get(x0 - 1, y) && matches(x0 - 1, y) {
            x0 -= 1;
        }
        let mut x1 = x + 1;
        while x1 < w && !filled.get(x1, y) && matches(x1, y) {
            x1 += 1;
        }
        for px in x0..x1 {
            filled.set(px, y);
        }
        bounds = grow_bounds(bounds, x0, y);
        bounds = grow_bounds(bounds, x1 - 1, y);
        for ny in [y.checked_sub(1), (y + 1 < h).then_some(y + 1)]
            .into_iter()
            .flatten()
        {
            // One seed per run of matching, unfilled pixels of the neighbouring row.
            let mut in_run = false;
            for px in x0..x1 {
                let open = !filled.get(px, ny) && matches(px, ny);
                if open && !in_run {
                    stack.push((px, ny));
                }
                in_run = open;
            }
        }
    }
    let (mask, bounds) = if grow == 0 {
        (filled, bounds)
    } else {
        dilate(&filled, bounds, grow)
    };
    let (bw, bh) = (bounds.2 - bounds.0, bounds.3 - bounds.1);
    let cells = (0..bh).flat_map(|r| (0..bw).map(move |c| (bounds.0 + c, bounds.1 + r)));
    let mut region = FillRegion::from_mask(
        (bounds.0, bounds.1),
        (bw, bh),
        cells.map(|(x, y)| mask.get(x, y)),
    );
    region.seed = seed;
    region.tolerance = tolerance.clamp(0.0, 1.0);
    Some(region)
}

/// `mask` grown by `by` pixels (a square neighbourhood), with its new bounds.
fn dilate(mask: &BitMask, b: Bounds, by: u32) -> (BitMask, Bounds) {
    let (w, h) = (mask.width, mask.height);
    let mut out = BitMask::new(w, h);
    let grown: Bounds = (
        b.0.saturating_sub(by),
        b.1.saturating_sub(by),
        (b.2 + by).min(w),
        (b.3 + by).min(h),
    );
    // Horizontally, then vertically: two passes of a 1-D grow make the square one.
    let mut rows = BitMask::new(w, h);
    for y in b.1..b.3 {
        let mut x = b.0;
        while x < b.2 {
            if mask.get(x, y) {
                let start = x;
                while x < b.2 && mask.get(x, y) {
                    x += 1;
                }
                for px in start.saturating_sub(by)..(x + by).min(w) {
                    rows.set(px, y);
                }
            } else {
                x += 1;
            }
        }
    }
    for x in grown.0..grown.2 {
        let mut y = b.1;
        while y < b.3 {
            if rows.get(x, y) {
                let start = y;
                while y < b.3 && rows.get(x, y) {
                    y += 1;
                }
                for py in start.saturating_sub(by)..(y + by).min(h) {
                    out.set(x, py);
                }
            } else {
                y += 1;
            }
        }
    }
    (out, grown)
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
    use std::time::Instant;

    use tiny_skia::{Color, FillRule, Paint, PathBuilder, Transform};

    use super::*;
    use crate::model::{Rgb8, Stroke};
    use crate::raster;

    /// A `w` × `h` transparent canvas with a black ring (an anti-aliased outline) at the centre.
    fn ring(w: u32, h: u32) -> Pixmap {
        let mut p = Pixmap::new(w, h).unwrap();
        let mut pb = PathBuilder::new();
        pb.push_circle(w as f32 / 2.0, h as f32 / 2.0, 20.0);
        pb.push_circle(w as f32 / 2.0, h as f32 / 2.0, 16.0);
        let path = pb.finish().unwrap();
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(Color::BLACK);
        p.fill_path(
            &path,
            &paint,
            FillRule::EvenOdd,
            Transform::identity(),
            None,
        );
        p
    }

    #[test]
    fn a_fill_inside_an_outline_stays_inside_and_covers_the_soft_edge() {
        let src = ring(100, 80);
        let r = flood(&src, (50, 40), DEFAULT_TOLERANCE, EDGE_GROW).unwrap();
        assert_eq!(r.seed, (50, 40));
        // Inside the 16 px radius, grown one pixel into the edge, never out past the ring.
        assert!(r.x >= 50 - 18 && r.x + r.width <= 50 + 18, "{r:?}");
        let area = r.area() as f32;
        let disc = std::f32::consts::PI * 16.0 * 16.0;
        assert!(area > disc * 0.95 && area < disc * 1.25, "{area} vs {disc}");
        // Painted over the ring: no pale pixel between the fill and the line.
        let mut out = src.clone();
        let fill = Stroke::fill(r, Rgb8::new(255, 0, 0), 1.0);
        raster::render_stroke(&mut out, &fill);
        for dx in 0..=16u32 {
            let px = raster::pixel_rgba(&out, 50 + dx, 40).unwrap();
            assert!(px[3] > 200, "a halo at dx {dx}: {px:?}");
        }
        // Outside the ring nothing was painted.
        assert_eq!(raster::pixel_rgba(&out, 5, 5).unwrap()[3], 0);
    }

    #[test]
    fn the_tolerance_decides_how_far_a_gradient_fills() {
        let mut src = Pixmap::new(256, 1).unwrap();
        for (x, px) in src.pixels_mut().iter_mut().enumerate() {
            let v = x as u8;
            *px = tiny_skia::PremultipliedColorU8::from_rgba(v, v, v, 255).unwrap();
        }
        let tight = flood(&src, (0, 0), 0.1, 0).unwrap();
        assert_eq!((tight.x, tight.width), (0, 27), "0 to round(25.5)");
        let loose = flood(&src, (0, 0), 1.0, 0).unwrap();
        assert_eq!(loose.width, 256);
        assert!(flood(&src, (256, 0), 0.5, 0).is_none());
    }

    #[test]
    fn growing_a_region_is_a_square_neighbourhood() {
        let mut src = Pixmap::new(9, 9).unwrap();
        src.fill(Color::BLACK);
        // One white pixel in the middle: the region is that pixel, grown into a 3 × 3 square.
        src.pixels_mut()[4 * 9 + 4] =
            tiny_skia::PremultipliedColorU8::from_rgba(255, 255, 255, 255).unwrap();
        let r = flood(&src, (4, 4), 0.0, 1).unwrap();
        assert_eq!((r.x, r.y, r.width, r.height), (3, 3, 3, 3));
        assert_eq!(r.runs, [0, 9]);
    }

    /// The bound of a whole-canvas fill at the default size: well under a second (an optimized
    /// build takes milliseconds) and a few MiB of working memory, stored as two numbers.
    #[test]
    fn a_full_2560_by_1600_fill_is_bounded_in_time_and_memory() {
        let src = Pixmap::new(2560, 1600).unwrap();
        let started = Instant::now();
        let r = flood(&src, (1280, 800), DEFAULT_TOLERANCE, EDGE_GROW).unwrap();
        let took = started.elapsed();
        assert_eq!((r.x, r.y, r.width, r.height), (0, 0, 2560, 1600));
        assert_eq!(r.runs, [0, 4_096_000]);
        assert!(r.heap_bytes() < 1024);
        // The working set: two bit masks of 512 KiB each.
        assert_eq!(BitMask::new(2560, 1600).heap_bytes(), 512_000);
        // Generous for an unoptimized test build on a loaded machine.
        assert!(took.as_secs_f32() < 20.0, "took {took:?}");
        let mut out = Pixmap::new(2560, 1600).unwrap();
        raster::render_stroke(&mut out, &Stroke::fill(r, Rgb8::new(1, 2, 3), 1.0));
        assert_eq!(
            raster::pixel_rgba(&out, 2559, 1599).unwrap(),
            [1, 2, 3, 255]
        );
    }
}
