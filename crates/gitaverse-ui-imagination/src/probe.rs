//! Measurement helpers for the renderer's tests (every brush's module uses them): ink per
//! column, peak alpha, edge positions and widths, a brute-force reference rasterizer, hashes
//! and mirror comparisons.

#![allow(
    clippy::many_single_char_names,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    reason = "test measurements on small pixmaps"
)]

use tiny_skia::Pixmap;

use crate::law::Mode;
use crate::model::{BrushKind, Dynamics, Rgb8, Stroke, StrokePoint};
use crate::outline::Span;

/// The alpha of pixel `(x, y)`, 0 to 1 (0 outside the pixmap).
pub(crate) fn alpha(p: &Pixmap, x: i32, y: i32) -> f32 {
    if x < 0 || y < 0 || x >= p.width() as i32 || y >= p.height() as i32 {
        return 0.0;
    }
    f32::from(p.data()[(y as usize * p.width() as usize + x as usize) * 4 + 3]) / 255.0
}

/// The alpha summed down column `x` over rows `y0..y1`.
pub(crate) fn column_ink(p: &Pixmap, x: i32, y0: i32, y1: i32) -> f32 {
    (y0..y1).map(|y| alpha(p, x, y)).sum()
}

/// The mean of [`column_ink`] over columns `x0..x1` (all rows).
pub(crate) fn mean_column_ink(p: &Pixmap, x0: i32, x1: i32) -> f32 {
    let h = p.height() as i32;
    (x0..x1).map(|x| column_ink(p, x, 0, h)).sum::<f32>() / (x1 - x0) as f32
}

/// The largest alpha in `x0..x1` × `y0..y1`.
pub(crate) fn peak_alpha(p: &Pixmap, x0: i32, x1: i32, y0: i32, y1: i32) -> f32 {
    let mut m: f32 = 0.0;
    for y in y0..y1 {
        for x in x0..x1 {
            m = m.max(alpha(p, x, y));
        }
    }
    m
}

/// The alpha at point `(x, y)` (pixel centres at `i + 0.5`), bilinear.
pub(crate) fn bilinear(p: &Pixmap, x: f32, y: f32) -> f32 {
    let (u, v) = (x - 0.5, y - 0.5);
    let (x0, y0) = (u.floor(), v.floor());
    let (fx, fy) = (u - x0, v - y0);
    let (i, j) = (x0 as i32, y0 as i32);
    let top = alpha(p, i, j) + (alpha(p, i + 1, j) - alpha(p, i, j)) * fx;
    let bottom = alpha(p, i, j + 1) + (alpha(p, i + 1, j + 1) - alpha(p, i, j + 1)) * fx;
    top + (bottom - top) * fy
}

/// Where column `x`'s alpha first crosses half of `level` going down from row `from` to row
/// `to` (pixel centres, linear between them), `None` if it never does.
pub(crate) fn edge_in_column(p: &Pixmap, x: i32, from: i32, to: i32, level: f32) -> Option<f32> {
    let half = level * 0.5;
    let step = if to >= from { 1 } else { -1 };
    let mut y = from;
    while y != to {
        let (a, b) = (alpha(p, x, y), alpha(p, x, y + step));
        if (a < half) != (b < half) {
            let t = (half - a) / (b - a);
            return Some(y as f32 + 0.5 + t * step as f32);
        }
        y += step;
    }
    None
}

/// The 10 %–90 % width of an edge, pixels, along the line through `at` with unit direction
/// `normal` (from inside to outside), sampled bilinearly every 1/16 pixel over ±`reach`.
pub(crate) fn edge_width(p: &Pixmap, at: (f32, f32), normal: (f32, f32), reach: f32) -> f32 {
    let n = (reach * 32.0) as i32;
    let samples: Vec<(f32, f32)> = (0..=n)
        .map(|k| {
            let d = -reach + k as f32 / 16.0;
            (d, bilinear(p, at.0 + normal.0 * d, at.1 + normal.1 * d))
        })
        .collect();
    let top = samples.iter().map(|s| s.1).fold(0.0, f32::max);
    let cross = |level: f32| {
        samples
            .windows(2)
            .find(|w| w[0].1 >= level && w[1].1 < level)
            .map(|w| w[0].0 + (w[0].1 - level) / (w[0].1 - w[1].1) / 16.0)
    };
    match (cross(0.9 * top), cross(0.1 * top)) {
        (Some(a), Some(b)) => b - a,
        _ => f32::INFINITY,
    }
}

/// The 10 %–90 % width of an oblique straight edge, pixels: every pixel within `reach` of the
/// edge line through `at` (unit `normal`, inside to outside) and within `along` of `at` along
/// it, binned by its distance from the line in 1/16 pixel, the bins' means joined into one
/// profile. Pixels of an oblique edge sample every phase of the pixel grid, so this is the
/// edge's own profile, without the widening of interpolating between pixel centres.
pub(crate) fn edge_profile_width(
    p: &Pixmap,
    at: (f32, f32),
    normal: (f32, f32),
    reach: f32,
    along: f32,
) -> f32 {
    let bins = (reach * 32.0) as usize + 1;
    let mut sum = vec![0.0f32; bins];
    let mut count = vec![0u32; bins];
    let r = (reach + along) as i32 + 1;
    let (cx, cy) = (at.0 as i32, at.1 as i32);
    for y in cy - r..=cy + r {
        for x in cx - r..=cx + r {
            let (dx, dy) = (x as f32 + 0.5 - at.0, y as f32 + 0.5 - at.1);
            let d = dx * normal.0 + dy * normal.1;
            let t = -dx * normal.1 + dy * normal.0;
            if d.abs() > reach || t.abs() > along {
                continue;
            }
            let k = ((d + reach) * 16.0).round() as usize;
            if k < bins {
                sum[k] += alpha(p, x, y);
                count[k] += 1;
            }
        }
    }
    let profile: Vec<(f32, f32)> = (0..bins)
        .filter(|k| count[*k] > 0)
        .map(|k| (k as f32 / 16.0 - reach, sum[k] / count[k] as f32))
        .collect();
    let top = profile.iter().map(|s| s.1).fold(0.0, f32::max);
    let cross = |level: f32| {
        profile
            .windows(2)
            .find(|w| w[0].1 >= level && w[1].1 < level)
            .map(|w| w[0].0 + (w[0].1 - level) / (w[0].1 - w[1].1) * (w[1].0 - w[0].0))
    };
    match (cross(0.9 * top), cross(0.1 * top)) {
        (Some(a), Some(b)) => b - a,
        _ => f32::INFINITY,
    }
}

/// The alpha along row `y`, columns `x0..x1`.
pub(crate) fn row_profile(p: &Pixmap, y: i32, x0: i32, x1: i32) -> Vec<f32> {
    (x0..x1).map(|x| alpha(p, x, y)).collect()
}

/// A brute-force reference of `spans` (one stroke, render pixels, the target's pixel `(0, 0)`
/// at render pixel `(0, 0)`), `w` × `h` pixels: each pixel the mean over 16 × 16 subsamples of
/// the largest tone of the discs (densely sampled along each span, radius and tone linear)
/// that hold the subsample. Solid strokes have tone 1.
pub(crate) fn reference(spans: &[Span], mode: Mode, w: u32, h: u32) -> Vec<f32> {
    const SS: usize = 16;
    let (gw, gh) = (w as usize * SS, h as usize * SS);
    let mut grid = vec![0.0f32; gw * gh];
    for s in spans {
        let (a, b) = (&s.a, &s.b);
        let len = (b.x - a.x).hypot(b.y - a.y);
        let steps = ((len / 0.05).ceil() as usize).max(1);
        for k in 0..=steps {
            let t = k as f32 / steps as f32;
            let (cx, cy) = (a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
            let r = a.r + (b.r - a.r) * t;
            let tone = if mode == Mode::Solid {
                1.0
            } else {
                a.tone + (b.tone - a.tone) * t
            };
            if r <= 0.0 {
                continue;
            }
            let x0 = (((cx - r) * SS as f32).floor().max(0.0)) as usize;
            let x1 = (((cx + r) * SS as f32).ceil() as usize).min(gw);
            let y0 = (((cy - r) * SS as f32).floor().max(0.0)) as usize;
            let y1 = (((cy + r) * SS as f32).ceil() as usize).min(gh);
            for gy in y0..y1 {
                let py = (gy as f32 + 0.5) / SS as f32 - cy;
                for gx in x0..x1 {
                    let px = (gx as f32 + 0.5) / SS as f32 - cx;
                    if px * px + py * py <= r * r {
                        let v = &mut grid[gy * gw + gx];
                        *v = v.max(tone);
                    }
                }
            }
        }
    }
    let mut out = vec![0.0f32; w as usize * h as usize];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let mut sum = 0.0;
            for sy in 0..SS {
                for sx in 0..SS {
                    sum += grid[(y * SS + sy) * gw + x * SS + sx];
                }
            }
            out[y * w as usize + x] = sum / (SS * SS) as f32;
        }
    }
    out
}

/// FNV-1a over a pixmap's bytes.
pub(crate) fn fnv(p: &Pixmap) -> u64 {
    p.data().iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The largest alpha difference between `a` and `b` mirrored left to right (both the same
/// size).
pub(crate) fn mirror_diff(a: &Pixmap, b: &Pixmap) -> f32 {
    let (w, h) = (a.width() as i32, a.height() as i32);
    let mut worst: f32 = 0.0;
    for y in 0..h {
        for x in 0..w {
            worst = worst.max((alpha(a, x, y) - alpha(b, w - 1 - x, y)).abs());
        }
    }
    worst
}

/// The largest alpha difference between two pixmaps of one size.
pub(crate) fn max_diff(a: &Pixmap, b: &Pixmap) -> f32 {
    a.data()
        .chunks(4)
        .zip(b.data().chunks(4))
        .map(|(p, q)| f32::from(p[3].abs_diff(q[3])) / 255.0)
        .fold(0.0, f32::max)
}

/// A black stroke of `brush` through `points` (`(x, y, pressure)`) at `size`, opacity 1.
pub(crate) fn stroke_from(
    points: &[(f32, f32, f32)],
    brush: BrushKind,
    size: f32,
    dynamics: Dynamics,
) -> Stroke {
    Stroke {
        brush,
        color: Rgb8::BLACK,
        size,
        opacity: 1.0,
        points: points
            .iter()
            .map(|(x, y, p)| StrokePoint::new(*x, *y, *p))
            .collect(),
        fill: None,
        dynamics: Some(dynamics),
    }
}

/// A transparent pixmap of `w` × `h` with `stroke` rendered at `scale`.
pub(crate) fn render(stroke: &Stroke, w: u32, h: u32, scale: f32) -> Pixmap {
    let mut p = Pixmap::new(w, h).unwrap_or_else(|| unreachable!("a test pixmap"));
    crate::raster::render_stroke_scaled(&mut p, stroke, scale);
    p
}
