//! The airbrush's laws: its width and flow over pressure, and the spray it deposits along a
//! stroke's spine.
//!
//! A stroke deposits optical depth: the exact line integral of a round kernel along its spans
//! (the limit of infinitely dense dabs, so there are no dab stripes), summed per pixel in fixed
//! point and turned into coverage once (`1 - exp(-D)`, see `coverage`). One long straight pass
//! has its [`depth`] at its centre, whatever the span lengths, and flow builds up where a
//! stroke passes over itself.
//!
//! | Engine | Radius (share of half the size) | Centre coverage of one pass at pressure p | Kernel |
//! |---|---|---|---|
//! | 1 (classic) | 0.3 + 0.7p | 1 - (0.96 - 0.36p)^(1/3) | (1 - ρ)² |
//! | 2 | 0.6 + 0.4p | 0.08 + 0.32p | (1 - ρ)² |
//! | 3 | 0.6 + 0.4p | 0.15 + 0.75p | a Gaussian brought to 0 at the radius (see below) |
//!
//! Engines 1 and 2 keep the falloff of their old dabs, `(1 - ρ)²` (ρ the distance from the
//! spine over the radius), integrated exactly along each span through a table. Engine 3's
//! kernel is `e^(-3ρ²)` less the line that meets it at the radius with the same slope, scaled
//! to 1 at the centre: as soft as `(1 - ρ²)³` at its centre, 0 at the radius without a kink
//! (no rim), and with less ripple where passes overlap (parallel strokes a quarter of the size
//! apart, 60 % opacity: under 1 % at pressure 0.6, at most 3.6 % at any pressure, against
//! 1.7 % and 7.4 % for `(1 - ρ²)³`). Its line integral comes from two tables (`e^(-3y²)`
//! across, `∫ e^(-3s²) ds` along) and a cubic. With the default opacity of 60 %, one
//! full-pressure engine-3 pass reaches 54 %.
//!
//! A stroke shorter than half the size also dwells at its first point, fading out as it grows
//! to that length: a tap leaves half a pass's centre coverage (engine 3) or one old dab
//! (engines 1 and 2).

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "the kernels' formulas; table indices are small and non-negative"
)]

use std::sync::OnceLock;

use crate::model::Engine;
use crate::outline::Span;

/// The share of half the size the airbrush's radius is at pressure `p` (0 to 1).
pub(crate) fn radius_factor(engine: Engine, p: f32) -> f32 {
    match engine {
        Engine::Classic => 0.3 + 0.7 * p,
        // Engine 4 changes only the pencil.
        Engine::V2 | Engine::V3 | Engine::V4 => 0.6 + 0.4 * p,
    }
}

/// The centre coverage of one long engine-3 pass at pressure `p` (0 to 1), before the stroke
/// opacity.
fn flow(p: f32) -> f32 {
    0.15 + 0.75 * p
}

/// The optical depth at the centre of one long pass at pressure `p` (0 to 1), before the
/// stroke opacity.
pub(crate) fn depth(engine: Engine, p: f32) -> f32 {
    match engine {
        Engine::Classic => -(0.96 - 0.36 * p).ln() / 3.0,
        Engine::V2 => -(0.92 - 0.32 * p).ln(),
        Engine::V3 | Engine::V4 => -(1.0 - flow(p)).ln(),
    }
}

/// The flattening at render radius `r`: (position tolerance, longest span), render pixels.
pub(crate) fn flatten(r_render: f32) -> (f32, f32) {
    ((r_render / 64.0).max(0.05), (r_render / 2.0).max(4.0))
}

/// The arc length at the start of a stroke now `total` long within which its deposit can
/// still change (the dwell fades out as the stroke grows to half the size).
pub(crate) fn unsettled_start(engine: Engine, size: f32, total: f32) -> f32 {
    let _ = engine;
    let reach = dwell_reach(size);
    if total < reach { reach } else { 0.0 }
}

/// How long a stroke dwells at its first point, canvas pixels: half the size (the radius at
/// full pressure).
fn dwell_reach(size: f32) -> f32 {
    size * 0.5
}

/// The depth a tap leaves at its centre, for a pass whose centre depth is `tone`: engine 3 half
/// the pass's centre coverage, engines 1 and 2 one old dab (3/8 of the pass's depth: an old
/// pass overlapped 8/3 dabs at its centre).
fn tap_depth(engine: Engine, tone: f32) -> f32 {
    match engine {
        Engine::V3 | Engine::V4 => -(0.5 + 0.5 * (-tone).exp()).ln(),
        Engine::Classic | Engine::V2 => 0.375 * tone,
    }
}

/// The spray's falloff from the spine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kernel {
    /// A Gaussian brought smoothly to 0 at the radius (engine 3).
    Gauss,
    /// `(1 - ρ)²`, the old dabs' (engines 1 and 2).
    Dab,
}

/// The engine-3 kernel's steepness: `K(ρ) = (e^(-aρ²) - e^(-a) (1 + a (1 - ρ²))) / (1 - e^(-a)
/// (1 + a))`, a Gaussian less the line that meets it at the radius with the same slope, so it
/// reaches 0 there without a kink (no rim).
const GAUSS_A: f64 = 3.0;
/// [`GAUSS_A`] in `f32`, for the per-pixel terms.
const GAUSS_A32: f32 = 3.0;
/// Steps of the Gaussian tables over 0..=1.
const GAUSS_STEPS: usize = 1024;

/// Rows of the table of [`Kernel::Dab`]'s line integral (offsets 0..=1 from the spine).
const DAB_ROWS: usize = 129;
/// Columns of the table (positions -1..=1 along the line).
const DAB_COLS: usize = 257;

/// The kernels' tables, built once in `f64` and stored as `f32`, read with linear
/// interpolation.
struct Tables {
    /// [`dab_integral_exact`] over `y` in 0..=1 and `w` in -1..=1 at 1/128 steps.
    dab: Vec<f32>,
    /// `e^(-a u)` over `u` (a squared distance in radii) in 0..=1.
    gauss: Vec<f32>,
    /// `∫ e^(-a s²) ds` from 0 to `w`, `w` in 0..=1.
    gauss_sum: Vec<f32>,
    /// `e^(-a)`, the slope of the line taken off the Gaussian.
    floor: f32,
    /// One over `1 - e^(-a) (1 + a)`, the kernel's scale (1 at its centre).
    scale: f32,
    /// The kernel's integral along a whole line through its centre.
    line: f32,
}

impl std::fmt::Debug for Tables {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tables")
    }
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut dab = Vec::with_capacity(DAB_ROWS * DAB_COLS);
        for i in 0..DAB_ROWS {
            for j in 0..DAB_COLS {
                let y = i as f64 / 128.0;
                let w = j as f64 / 128.0 - 1.0;
                dab.push(dab_integral_exact(y, w) as f32);
            }
        }
        let n = GAUSS_STEPS as f64;
        let gauss = (0..=GAUSS_STEPS)
            .map(|i| (-GAUSS_A * i as f64 / n).exp() as f32)
            .collect();
        // Simpson's rule on 16 sub-steps per entry.
        let f = |s: f64| (-GAUSS_A * s * s).exp();
        let mut sum = 0.0f64;
        let mut gauss_sum = Vec::with_capacity(GAUSS_STEPS + 1);
        gauss_sum.push(0.0);
        for i in 0..GAUSS_STEPS {
            let (a, h) = (i as f64 / n, 1.0 / n / 16.0);
            for k in 0..16 {
                let x = a + f64::from(k) * h;
                sum += h / 6.0 * (f(x) + 4.0 * f(x + h / 2.0) + f(x + h));
            }
            gauss_sum.push(sum as f32);
        }
        let floor = (-GAUSS_A).exp();
        let scale = 1.0 / (1.0 - floor * (1.0 + GAUSS_A));
        // ∫ K over a whole line through the centre: 2 (E(1) - e^(-a) (1 + a - a / 3)).
        let line = 2.0 * (sum - floor * (1.0 + GAUSS_A - GAUSS_A / 3.0)) * scale;
        Tables {
            dab,
            gauss,
            gauss_sum,
            floor: floor as f32,
            scale: scale as f32,
            line: line as f32,
        }
    })
}

/// The integral of `(1 - √(y² + s²))²` over `s` from 0 to `w` (both in radii), clamped to the
/// kernel's support, over the integral of a whole line through the centre (2/3): a whole line
/// at offset `y` has `G(y, 1) - G(y, -1)`.
fn dab_integral_exact(y: f64, w: f64) -> f64 {
    let y = y.abs();
    if y >= 1.0 {
        return 0.0;
    }
    let half = (1.0 - y * y).sqrt();
    let wc = w.abs().min(half);
    let r = (y * y + wc * wc).sqrt();
    // ∫ √(y² + s²) ds = (w r + y² asinh(w / y)) / 2.
    let root = if y > 0.0 {
        f64::midpoint(wc * r, y * y * ((wc + r) / y).ln())
    } else {
        0.5 * wc * wc
    };
    let c = wc - 2.0 * root + y * y * wc + wc * wc * wc / 3.0;
    (c / (2.0 / 3.0)).copysign(w)
}

/// The dab table at `y` (0..1) and `w` (-1..=1), bilinear.
#[inline]
fn dab_integral(t: &[f32], y: f32, w: f32) -> f32 {
    let fy = y * 128.0;
    let iy = (fy as usize).min(DAB_ROWS - 2);
    let ty = fy - iy as f32;
    let fw = (w + 1.0) * 128.0;
    let iw = (fw as usize).min(DAB_COLS - 2);
    let tw = fw - iw as f32;
    let i = iy * DAB_COLS + iw;
    let a = t[i] + (t[i + 1] - t[i]) * tw;
    let j = i + DAB_COLS;
    let b = t[j] + (t[j + 1] - t[j]) * tw;
    a + (b - a) * ty
}

/// A Gaussian table at `x` in 0..=1, linear.
#[inline]
fn lookup(t: &[f32], x: f32) -> f32 {
    let f = x * GAUSS_STEPS as f32;
    let i = (f as usize).min(GAUSS_STEPS - 1);
    let u = f - i as f32;
    t[i] + (t[i + 1] - t[i]) * u
}

/// `∫ e^(-a s²) ds` from 0 to `w`, `w` in -1..=1 (odd).
#[inline]
fn gauss_sum(t: &Tables, w: f32) -> f32 {
    lookup(&t.gauss_sum, w.abs()).copysign(w)
}

/// One span prepared for [`at`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Air {
    /// The span's start, render pixels.
    ax: f32,
    ay: f32,
    /// Its unit direction (`(1, 0)` for a disc).
    ex: f32,
    ey: f32,
    /// Its length over the radius.
    len: f32,
    /// The kernel radius and its inverse, render pixels (0 for no spray).
    r: f32,
    inv_r: f32,
    /// The depth of one long pass over the kernel's integral along a whole line.
    line: f32,
    /// The depth dwelt at the start (0 but on a stroke's first span while it is short).
    dwell: f32,
    kernel: Kernel,
    tables: &'static Tables,
}

/// Prepares `span` of a stroke now `total` canvas pixels long, of diameter `size`, drawn at
/// `scale`. The radius and the depth are the means of the span's knots (spans are short
/// against their change, see [`flatten`]).
pub(crate) fn prepare(engine: Engine, span: &Span, total: f32, size: f32, scale: f32) -> Air {
    let (a, b) = (span.a, span.b);
    let r = f32::midpoint(a.r, b.r);
    let tone = f32::midpoint(a.tone, b.tone);
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let l = (dx * dx + dy * dy).sqrt();
    let (ex, ey) = if l > 1e-6 {
        (dx / l, dy / l)
    } else {
        (1.0, 0.0)
    };
    let inv_r = if r > 1e-3 { 1.0 / r } else { 0.0 };
    let reach = dwell_reach(size);
    let dwell = if span.before.is_none() && reach > 0.0 {
        // At the first knot (with the span's radius), fading out as the stroke grows.
        (1.0 - total / reach).max(0.0) * tap_depth(engine, a.tone)
    } else {
        0.0
    };
    let kernel = match engine {
        Engine::V3 | Engine::V4 => Kernel::Gauss,
        Engine::Classic | Engine::V2 => Kernel::Dab,
    };
    let tables = tables();
    let line = match kernel {
        Kernel::Gauss => tone / tables.line,
        // The table is normalized to a whole line.
        Kernel::Dab => tone,
    };
    // The path the span stands for (render pixels): longer than its chord where the pen
    // circled or scribbled on one spot (see `outline::Coalesce`). The span deposits as much as
    // that path: along its chord, denser by their ratio, or, where the chord is a mere fraction
    // of the radius, all of it at its start (a path of length `arc` deposits `line × arc / r`
    // there, in the units of the dwell: the kernel at the centre is 1, and the old dab's
    // whole line is 2/3 of a radius).
    let arc = ((b.s - a.s) * scale).max(0.0);
    let point = l < 0.05 * r;
    let (line, dwell) = if point {
        let mass = match kernel {
            Kernel::Gauss => line,
            Kernel::Dab => 1.5 * line,
        } * arc
            * inv_r;
        (line, dwell + mass)
    } else {
        (line * (arc / l).max(1.0), dwell)
    };
    Air {
        ax: a.x,
        ay: a.y,
        ex,
        ey,
        len: if point { 0.0 } else { l * inv_r },
        r: if inv_r > 0.0 { r } else { 0.0 },
        inv_r,
        line,
        dwell,
        kernel,
        tables,
    }
}

/// The render-pixel box `(x0, y0, x1, y1)` outside which [`at`] is 0.
pub(crate) fn reach(air: &Air) -> [f32; 4] {
    let (bx, by) = (
        air.ax + air.ex * air.len * air.r,
        air.ay + air.ey * air.len * air.r,
    );
    [
        air.ax.min(bx) - air.r,
        air.ay.min(by) - air.r,
        air.ax.max(bx) + air.r,
        air.ay.max(by) + air.r,
    ]
}

/// The capsule outside which [`at`] is 0: its axis from `a` to `b` and its radius, render
/// pixels (the stamper visits only the pixels within it).
pub(crate) fn extent(air: &Air) -> ([f32; 2], [f32; 2], f32) {
    (
        [air.ax, air.ay],
        [
            air.ax + air.ex * air.len * air.r,
            air.ay + air.ey * air.len * air.r,
        ],
        air.r,
    )
}

/// The depth the span adds at render point `(px, py)` (a pixel centre).
#[inline]
pub(crate) fn at(air: &Air, px: f32, py: f32) -> f32 {
    if air.inv_r <= 0.0 {
        return 0.0;
    }
    let (qx, qy) = ((px - air.ax) * air.inv_r, (py - air.ay) * air.inv_r);
    let x = qx * air.ex + qy * air.ey;
    let y = qy * air.ex - qx * air.ey;
    let a2 = 1.0 - y * y;
    if a2 <= 0.0 {
        return 0.0;
    }
    let mut d = 0.0;
    let t = air.tables;
    match air.kernel {
        Kernel::Gauss => {
            if air.len > 0.0 {
                let half = a2.sqrt();
                let w0 = (-x).max(-half);
                let w1 = (air.len - x).min(half);
                if w1 > w0 {
                    // ∫ K ds = e^(-a y²) ∫ e^(-a s²) ds - e^(-a) ∫ (1 + a - a y² - a s²) ds.
                    let y2 = y * y;
                    let across = lookup(&t.gauss, y2);
                    let along = gauss_sum(t, w1) - gauss_sum(t, w0);
                    let line = (1.0 + GAUSS_A32 - GAUSS_A32 * y2) * (w1 - w0)
                        - GAUSS_A32 / 3.0 * (w1 * w1 * w1 - w0 * w0 * w0);
                    d = (air.line * t.scale * (across * along - t.floor * line)).max(0.0);
                }
            }
            if air.dwell > 0.0 {
                let rho2 = qx * qx + qy * qy;
                if rho2 < 1.0 {
                    let k = lookup(&t.gauss, rho2) - t.floor * (1.0 + GAUSS_A32 * (1.0 - rho2));
                    d += air.dwell * t.scale * k.max(0.0);
                }
            }
        }
        Kernel::Dab => {
            if air.len > 0.0 {
                // The table is flat beyond the kernel's support: no need to clip to it.
                let w0 = (-x).clamp(-1.0, 1.0);
                let w1 = (air.len - x).clamp(-1.0, 1.0);
                if w1 > w0 {
                    let ay = y.abs();
                    d = air.line * (dab_integral(&t.dab, ay, w1) - dab_integral(&t.dab, ay, w0));
                }
            }
            if air.dwell > 0.0 {
                let rho2 = qx * qx + qy * qy;
                if rho2 < 1.0 {
                    let k = 1.0 - rho2.sqrt();
                    d += air.dwell * k * k;
                }
            }
        }
    }
    d.max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outline::Knot;

    fn knot(x: f32, r: f32, tone: f32) -> Knot {
        Knot {
            x,
            y: 0.0,
            r,
            tone,
            p: 1.0,
            soft: 0.0,
            s: x,
        }
    }

    #[test]
    fn a_long_pass_has_its_depth_at_its_centre_whatever_the_spans() {
        for len in [1.0f32, 4.0, 13.0] {
            let mut sum = 0.0;
            let mut x = -200.0;
            while x < 200.0 {
                let span = Span {
                    a: knot(x, 20.0, 0.7),
                    b: knot(x + len, 20.0, 0.7),
                    before: Some([x - len, 0.0]),
                    before_r: 0.0,
                    last: false,
                };
                sum += at(&prepare(Engine::V3, &span, 400.0, 40.0, 1.0), 0.3, 0.0);
                x += len;
            }
            assert!((sum - 0.7).abs() < 1e-3, "{len}: {sum}");
        }
    }

    #[test]
    fn the_spray_is_zero_outside_its_reach() {
        let span = Span {
            a: knot(0.0, 10.0, 1.0),
            b: knot(5.0, 10.0, 1.0),
            before: None,
            before_r: 0.0,
            last: true,
        };
        let air = prepare(Engine::V3, &span, 5.0, 20.0, 1.0);
        let [x0, y0, x1, y1] = reach(&air);
        assert!(at(&air, x0 - 0.1, 0.0) == 0.0 && at(&air, x1 + 0.1, 0.0) == 0.0);
        assert!(at(&air, 2.0, y0 - 0.1) == 0.0 && at(&air, 2.0, y1 + 0.1) == 0.0);
        assert!(at(&air, 2.0, 0.0) > 0.0);
    }
}

#[cfg(test)]
#[allow(clippy::cast_precision_loss, clippy::float_cmp, reason = "test data")]
mod stroke_tests {
    use super::*;
    use crate::law::BrushParams;
    use crate::model::{BrushKind, Dynamics, PressureDrives, Rgb8, Stroke, StrokePoint};
    use crate::probe::{self, alpha};

    fn line(size: f32, opacity: f32) -> Stroke {
        Stroke {
            brush: BrushKind::Airbrush,
            color: Rgb8::new(200, 0, 0),
            size,
            opacity,
            points: (0..=10)
                .map(|i| StrokePoint::new(10.0 + i as f32 * 8.0, 50.0, 1.0))
                .collect(),
            fill: None,
            dynamics: None,
        }
    }

    #[test]
    fn the_spray_is_soft_and_fades_to_nothing() {
        let a = probe::render(&line(40.0, 1.0), 100, 100, 1.0);
        assert!(alpha(&a, 50, 50) > alpha(&a, 50, 65));
        assert_eq!(alpha(&a, 50, 90), 0.0);
    }

    #[test]
    fn its_classic_pressure_drives_the_flow_and_engine_2_also_the_size() {
        let air = BrushParams::new(BrushKind::Airbrush, 40.0);
        assert_eq!(air.radius(0.1), air.radius(1.0));
        assert!(air.tone(0.1) < air.tone(1.0));
        let both = BrushParams::new(BrushKind::Airbrush, 2.0).with_dynamics(Dynamics {
            pressure: PressureDrives::Both,
            tilt: false,
            engine: Engine::V2,
            taper: false,
            taper_length: crate::model::TaperLength::DEFAULT,
        });
        for p in [0.0f32, 0.3, 1.0] {
            assert!((both.radius(p) - (0.6 + 0.4 * p).max(0.35)).abs() < 1e-5);
            assert!((both.tone(p) - (-(1.0 - (0.08 + 0.32 * p)).ln())).abs() < 1e-5);
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::float_cmp,
    reason = "test measurements"
)]
mod spray_tests {
    use tiny_skia::Pixmap;

    use super::*;
    use crate::coverage::{self, StampCtx};
    use crate::law::BrushParams;
    use crate::model::{BrushKind, Dynamics, PressureDrives, Rgb8, Stroke};
    use crate::outline::Knot;
    use crate::probe::{self, alpha};
    use crate::raster::{self, Grid};

    fn dynamics(engine: Engine) -> Dynamics {
        Dynamics {
            pressure: PressureDrives::Both,
            tilt: false,
            engine,
            taper: false,
            taper_length: crate::model::TaperLength::DEFAULT,
        }
    }

    fn spray(engine: Engine, size: f32, opacity: f32, points: &[(f32, f32, f32)]) -> Stroke {
        Stroke {
            opacity,
            ..probe::stroke_from(points, BrushKind::Airbrush, size, dynamics(engine))
        }
    }

    /// A straight pass from `(x0, y)` to `(x1, y)` sampled every `step`, at pressure `p`.
    fn pass(x0: f32, x1: f32, y: f32, step: f32, p: f32) -> Vec<(f32, f32, f32)> {
        let n = ((x1 - x0) / step).round() as usize;
        (0..=n)
            .map(|i| (x0 + (x1 - x0) * i as f32 / n as f32, y, p))
            .collect()
    }

    /// Strokes rendered one over the other into a pixmap of `w` × `h` filled with `paper`.
    fn render_all(strokes: &[Stroke], w: u32, h: u32, paper: Option<Rgb8>) -> Pixmap {
        let mut p = Pixmap::new(w, h).unwrap();
        if let Some(c) = paper {
            p.fill(tiny_skia::Color::from_rgba8(c.r, c.g, c.b, 255));
        }
        for s in strokes {
            raster::render_stroke(&mut p, s);
        }
        p
    }

    /// The mean alpha of row `y` over columns `x0..x1`.
    fn row_mean(p: &Pixmap, y: i32, x0: i32, x1: i32) -> f32 {
        (x0..x1).map(|x| alpha(p, x, y)).sum::<f32>() / (x1 - x0) as f32
    }

    #[test]
    fn the_old_falloff_is_integrated_exactly() {
        // The table against the closed form and against a brute-force sum of the kernel.
        let t = &tables().dab;
        for (y, w) in [
            (0.0f32, 0.3f32),
            (0.1, -0.7),
            (0.37, 0.5),
            (0.8, 0.59),
            (0.95, -0.2),
        ] {
            let exact = dab_integral_exact(f64::from(y), f64::from(w)) as f32;
            assert!((dab_integral(t, y, w) - exact).abs() < 2e-4, "{y} {w}");
            let n = 20_000;
            let mut sum = 0.0f64;
            for i in 0..n {
                let s = f64::from(w) * (f64::from(i) + 0.5) / f64::from(n);
                let r = (f64::from(y).powi(2) + s * s).sqrt();
                if r < 1.0 {
                    sum += (1.0 - r).powi(2);
                }
            }
            let brute = (sum * f64::from(w) / f64::from(n) / (2.0 / 3.0)) as f32;
            assert!((brute - exact).abs() < 1e-4, "{y} {w}: {brute} vs {exact}");
        }
        // A whole line through the centre is 1; the support ends at the radius.
        assert!((dab_integral(t, 0.0, 1.0) - dab_integral(t, 0.0, -1.0) - 1.0).abs() < 1e-6);
        assert_eq!(dab_integral(t, 0.999, 0.5), dab_integral(t, 0.999, 1.0));
    }

    fn knot(x: f32, r: f32, tone: f32) -> Knot {
        Knot {
            x,
            y: 0.0,
            r,
            tone,
            p: 1.0,
            soft: 0.0,
            s: x,
        }
    }

    #[test]
    fn every_engine_has_its_depth_at_the_centre_of_a_long_pass() {
        for engine in [Engine::Classic, Engine::V2, Engine::V3] {
            for len in [1.0f32, 4.0, 13.0] {
                for y in [0.0f32, 0.04] {
                    let mut sum = 0.0;
                    let mut x = -200.0;
                    while x < 200.0 {
                        let span = Span {
                            a: knot(x, 20.0, 0.7),
                            b: knot(x + len, 20.0, 0.7),
                            before: Some([x - len, 0.0]),
                            before_r: 0.0,
                            last: false,
                        };
                        sum += at(&prepare(engine, &span, 400.0, 40.0, 1.0), 0.3, y);
                        x += len;
                    }
                    assert!((sum - 0.7).abs() < 3e-3, "{engine:?} {len} {y}: {sum}");
                }
            }
        }
    }

    /// The centre coverage (alpha at opacity 1) and the full width at half maximum of one
    /// long pass, measured as the old renderer was (`old-laws.md`): 161 samples 2 px apart at
    /// y = 100.3, the brush's default size 80 at `opacity`.
    fn centre_and_fwhm(engine: Engine, p: f32, opacity: f32) -> (f32, f32) {
        let s = spray(engine, 80.0, opacity, &pass(20.0, 340.0, 100.3, 2.0, p));
        let img = render_all(&[s], 360, 200, None);
        let centre = row_mean(&img, 100, 100, 280);
        let profile: Vec<f32> = (0..200).map(|y| row_mean(&img, y, 100, 280)).collect();
        let peak = profile.iter().copied().fold(0.0, f32::max);
        let fwhm = profile.iter().filter(|v| **v >= peak * 0.5).count() as f32;
        (centre, fwhm)
    }

    #[test]
    fn old_strokes_keep_their_tone_and_width() {
        // Today's renderer at the defaults (opacity 0.6): (pressure, centre, rows at half max).
        type Row = (f32, f32, f32);
        let old: [(Engine, [Row; 3]); 2] = [
            (
                Engine::Classic,
                [
                    (0.2, 0.0234, 13.0),
                    (0.6, 0.0557, 22.0),
                    (1.0, 0.0927, 31.0),
                ],
            ),
            (
                Engine::V2,
                [
                    (0.2, 0.0855, 21.0),
                    (0.6, 0.1597, 26.0),
                    (1.0, 0.2329, 32.0),
                ],
            ),
        ];
        for (engine, rows) in old {
            for (p, centre, fwhm) in rows {
                let (c, f) = centre_and_fwhm(engine, p, 0.6);
                assert!(
                    (c / centre - 1.0).abs() <= 0.035,
                    "{engine:?} {p}: {c} vs {centre}"
                );
                assert!(
                    (f - fwhm).abs() <= (0.03 * fwhm).max(1.0),
                    "{engine:?} {p}: {f}"
                );
            }
        }
    }

    #[test]
    fn engine_3_flows_to_ninety_percent_in_one_pass() {
        let (full, _) = centre_and_fwhm(Engine::V3, 1.0, 1.0);
        let (half, _) = centre_and_fwhm(Engine::V3, 0.5, 1.0);
        assert!((full - 0.90).abs() <= 0.02, "{full}");
        assert!((half - 0.525).abs() <= 0.02, "{half}");
        // A tap leaves half a pass.
        let tap = render_all(
            &[spray(Engine::V3, 80.0, 1.0, &[(50.0, 50.0, 1.0)])],
            100,
            100,
            None,
        );
        let t = alpha(&tap, 49, 49).max(alpha(&tap, 50, 50));
        assert!((t - 0.45).abs() <= 0.03, "{t}");
        // Two crossing full passes: nearly solid where they cross.
        let a = spray(Engine::V3, 80.0, 1.0, &pass(20.0, 340.0, 150.0, 2.0, 1.0));
        let mut b = spray(Engine::V3, 80.0, 1.0, &pass(20.0, 280.0, 180.0, 2.0, 1.0));
        for q in &mut b.points {
            (q.x, q.y) = (q.y, q.x);
        }
        let img = render_all(&[a, b], 360, 300, None);
        let cross = alpha(&img, 180, 150);
        assert!((cross - 0.99).abs() <= 0.01, "{cross}");
    }

    #[test]
    fn parallel_passes_blend_without_stripes() {
        // Five passes at the default size and opacity, a quarter of the size apart: between
        // the second and the fourth pass the tone is even (within 2 % at pressure 0.6 and 1;
        // a light touch, whose narrower spray leaves the passes further apart, within 4 %).
        for (p, most) in [(0.6f32, 0.02f32), (1.0, 0.02), (0.3, 0.04)] {
            let strokes: Vec<Stroke> = (0..5)
                .map(|k| {
                    let y = 100.0 + 20.0 * k as f32;
                    spray(Engine::V3, 80.0, 0.6, &pass(20.0, 380.0, y, 3.0, p))
                })
                .collect();
            let img = render_all(&strokes, 400, 300, None);
            let band: Vec<f32> = (120..=160).map(|y| row_mean(&img, y, 120, 280)).collect();
            let (lo, hi) = band
                .iter()
                .fold((f32::MAX, 0.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
            let mean = band.iter().sum::<f32>() / band.len() as f32;
            let ripple = (hi - lo) / mean;
            assert!(ripple <= most, "pressure {p}: {ripple}");
        }
    }

    /// The luminance (0 to 255) of pixel `i` (byte offset) of an opaque pixmap.
    fn luma(img: &Pixmap, i: usize) -> f64 {
        let d = img.data();
        0.2126 * f64::from(d[i]) + 0.7152 * f64::from(d[i + 1]) + 0.0722 * f64::from(d[i + 2])
    }

    /// The radially averaged luminance around `(cx, cy)` in 1 px annuli out to `r`, and the
    /// largest standard deviation within an annulus.
    fn radial(img: &Pixmap, cx: f32, cy: f32, r: usize) -> (Vec<f32>, f32) {
        let (mut sum, mut sq, mut n) = (vec![0.0f64; r], vec![0.0f64; r], vec![0.0f64; r]);
        let w = img.width() as i32;
        for y in 0..img.height() as i32 {
            for x in 0..w {
                let k = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) as usize;
                if k < r {
                    let v = luma(img, (y * w + x) as usize * 4);
                    n[k] += 1.0;
                    sum[k] += v;
                    sq[k] += v * v;
                }
            }
        }
        let mut spread = 0.0f32;
        let mean = (0..r)
            .map(|k| {
                let m = sum[k] / n[k];
                if k > 0 {
                    spread = spread.max((sq[k] / n[k] - m * m).max(0.0).sqrt() as f32);
                }
                m as f32
            })
            .collect();
        (mean, spread)
    }

    /// The largest rise of a profile that should only fall (toward darker paper).
    fn worst_reversal(profile: &[f32]) -> f32 {
        profile.windows(2).map(|w| w[1] - w[0]).fold(0.0, f32::max)
    }

    /// `taps` taps stacked at size 380 on the judge's blue-grey paper (its `rings2` probe):
    /// the worst rise of the radially averaged luminance and the largest spread within an
    /// annulus, in levels of 255.
    fn stacked_taps(taps: usize) -> (f32, f32) {
        let paper = Rgb8::new(0xa8, 0xbc, 0xd8);
        let mut s = spray(Engine::V3, 380.0, 1.0, &[(200.0, 200.0, 1.0)]);
        s.color = Rgb8::new(0xff, 0xe9, 0xb0);
        let img = render_all(&vec![s; taps], 400, 400, Some(paper));
        let (profile, spread) = radial(&img, 200.0, 200.0, 196);
        (worst_reversal(&profile[1..]), spread)
    }

    #[test]
    fn a_tap_deposits_a_smooth_mound_that_fades_to_nothing() {
        // The depth a tap of size 380 leaves, around its centre: it only falls, without a step
        // or a rim, and it is nearly nothing just inside the radius.
        let s = spray(Engine::V3, 380.0, 1.0, &[(200.0, 200.0, 1.0)]);
        let law = BrushParams::of(&s);
        let spans = crate::outline::spans(&s, 1.0);
        let mut state = Pixmap::new(400, 400).unwrap();
        coverage::stamp(
            &mut state,
            &spans,
            law,
            &StampCtx::open(0.0),
            Grid::canvas((0, 0)),
        );
        let depth = |x: usize| {
            let i = (200 * 400 + x) * 4;
            f64::from(u32::from_le_bytes(
                state.data()[i..i + 4].try_into().unwrap(),
            )) / 65536.0
        };
        let profile: Vec<f64> = (200..400).map(depth).collect();
        let centre = profile[0];
        assert!((centre - -(0.55f64.ln())).abs() < 0.01, "{centre}");
        for w in profile.windows(3) {
            assert!(w[1] <= w[0] + 1.0 / 65536.0);
            // No kink: the slope changes gently from pixel to pixel.
            assert!((w[2] - 2.0 * w[1] + w[0]).abs() < 2e-4, "{w:?}");
        }
        assert!(profile[186] < centre * 1e-3, "{}", profile[186]);
        assert_eq!(profile[195], 0.0);
    }

    /// Stacked taps and short strokes leave no contour rings: the averaged profile only falls
    /// (within half a level) and each annulus is noise of about a level and a half (the floor
    /// of eight strokes each dithered to 8 bits).
    ///
    /// The blend rounds every channel after its own per-pixel offset
    /// (`coverage::composite_deposit`): rounded to the nearest level, every pixel of one alpha
    /// carried the same error and stacked taps added it up into contours.
    #[test]
    fn stacked_taps_and_short_strokes_leave_no_rings() {
        for taps in [1usize, 4, 8] {
            let (reversal, spread) = stacked_taps(taps);
            assert!(reversal <= 0.5, "{taps} taps: {reversal}");
            assert!(spread <= 1.7, "{taps} taps: {spread}");
        }
        // The judge's `rings`: three short strokes per size, four sizes, from one spot.
        let paper = Rgb8::new(0xa8, 0xbc, 0xd8);
        let mut strokes = Vec::new();
        for (size, color) in [
            (380.0, Rgb8::new(0xff, 0xe9, 0xb0)),
            (260.0, Rgb8::new(0xff, 0xf0, 0xc0)),
            (160.0, Rgb8::new(0xff, 0xf8, 0xdc)),
            (90.0, Rgb8::WHITE),
        ] {
            for dx in [4.0f32, 5.0, 6.0] {
                let mut s = spray(
                    Engine::V3,
                    size,
                    1.0,
                    &[(200.0, 200.0, 1.0), (200.0 + dx, 201.0, 1.0)],
                );
                s.color = color;
                strokes.push(s);
            }
        }
        let img = render_all(&strokes, 400, 400, Some(paper));
        let (profile, spread) = radial(&img, 201.5, 200.3, 190);
        let reversal = worst_reversal(&profile[8..]);
        assert!(reversal <= 0.5, "{reversal}");
        assert!(spread <= 1.7, "{spread}");
    }

    /// Horizontal passes stacked over a flat colour (the sky of a landscape) leave no streaks:
    /// each row's mean, over 400 columns, sits on the smooth profile (a local quadratic fit)
    /// within a tenth of a level (standard deviation of the residual). Rounded to the nearest level, every pixel of one
    /// row carried the same error (0.3 to 0.5 levels).
    #[test]
    fn stacked_passes_leave_no_streaks() {
        const FIT: [f32; 9] = [-21.0, 14.0, 39.0, 54.0, 59.0, 54.0, 39.0, 14.0, -21.0];
        let paper = Rgb8::new(0x6a, 0x8c, 0xc8);
        let mut strokes = Vec::new();
        for k in 0..8 {
            let y = 150.0 + 7.0 * k as f32;
            let mut s = spray(Engine::V3, 160.0, 0.35, &pass(-60.0, 560.0, y, 6.0, 0.5));
            s.color = Rgb8::new(0xf4, 0xf8, 0xff);
            strokes.push(s);
        }
        let img = render_all(&strokes, 500, 320, Some(paper));
        let red = |x: u32, y: u32| f32::from(img.pixel(x, y).unwrap().red());
        let means: Vec<f32> = (60..280u32)
            .map(|y| (50..450u32).map(|x| red(x, y)).sum::<f32>() / 400.0)
            .collect();
        // The smooth profile: a local quadratic fit over nine rows (Savitzky-Golay).
        let residual: Vec<f32> = (4..means.len() - 4)
            .map(|i| {
                let fit = (0..9).map(|k| FIT[k] * means[i + k - 4]).sum::<f32>() / 231.0;
                means[i] - fit
            })
            .collect();
        let n = residual.len() as f32;
        let mean = residual.iter().sum::<f32>() / n;
        let sd = (residual
            .iter()
            .map(|r| (r - mean) * (r - mean))
            .sum::<f32>()
            / n)
            .sqrt();
        assert!(sd <= 0.1, "row streaks: {sd} levels");
    }

    #[test]
    fn a_closed_loop_deposits_once_all_round() {
        // A circle drawn back to its start: its centre line has the same depth all round, the
        // seam included (no double deposit where the end meets the start).
        let pts: Vec<(f32, f32, f32)> = (0..=72)
            .map(|i| {
                let a = (i as f32 * 5.0).to_radians();
                (200.0 + 120.0 * a.cos(), 200.0 + 120.0 * a.sin(), 0.5)
            })
            .collect();
        let s = spray(Engine::V3, 40.0, 1.0, &pts);
        assert!(crate::smoothing::closes(&s.points, s.size));
        let law = BrushParams::of(&s);
        let spans = crate::outline::spans(&s, 1.0);
        let mut state = Pixmap::new(400, 400).unwrap();
        coverage::stamp(
            &mut state,
            &spans,
            law,
            &StampCtx::open(754.0),
            Grid::canvas((0, 0)),
        );
        let depth = |x: f32, y: f32| {
            let i = (y as usize * 400 + x as usize) * 4;
            u32::from_le_bytes(state.data()[i..i + 4].try_into().unwrap()) as f32 / 65536.0
        };
        let samples: Vec<f32> = (0..360)
            .map(|d| {
                let a = (d as f32 + 0.5).to_radians();
                depth(200.0 + 120.0 * a.cos(), 200.0 + 120.0 * a.sin())
            })
            .collect();
        let (lo, hi) = samples
            .iter()
            .fold((f32::MAX, 0.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
        let mean = samples.iter().sum::<f32>() / samples.len() as f32;
        assert!((hi - lo) / mean <= 0.03, "{lo}..{hi}");
    }

    /// Hand-made spans (straight, curved, a pressure ramp, a tap) stamped in Deposit mode at
    /// three scales, hashed.
    #[cfg_attr(
        not(all(target_os = "linux", target_arch = "x86_64")),
        expect(
            dead_code,
            reason = "the one test that reads them is pinned to one platform"
        )
    )]
    fn golden_stamps() -> Vec<(String, u64)> {
        let mut out = Vec::new();
        for engine in [Engine::Classic, Engine::V2, Engine::V3] {
            for scale in [0.25f32, 1.0, 4.0] {
                let law =
                    BrushParams::new(BrushKind::Airbrush, 30.0).with_dynamics(dynamics(engine));
                let mut spans = Vec::new();
                let mut prev: Option<Knot> = None;
                let mut before = None;
                for i in 0..=24 {
                    let t = i as f32 / 24.0;
                    let p = 0.2 + 0.8 * t;
                    let k = Knot {
                        x: (10.0 + 60.0 * t) * scale,
                        y: (40.0 + 15.0 * (t * 5.0).sin()) * scale,
                        r: law.radius(p) * scale,
                        tone: law.tone(p),
                        p,
                        soft: 0.0,
                        s: 60.0 * t,
                    };
                    if let Some(a) = prev {
                        spans.push(Span {
                            a,
                            b: k,
                            before,
                            before_r: 0.0,
                            last: i == 24,
                        });
                        before = Some([a.x, a.y]);
                    }
                    prev = Some(k);
                }
                let tap = Knot {
                    x: 60.0 * scale,
                    y: 70.0 * scale,
                    r: law.radius(0.7) * scale,
                    tone: law.tone(0.7),
                    p: 0.7,
                    soft: 0.0,
                    s: 0.0,
                };
                let size = (100.0 * scale).ceil() as u32;
                let mut state = Pixmap::new(size, size).unwrap();
                let grid = Grid {
                    offset: (0, 0),
                    scale,
                };
                coverage::stamp(&mut state, &spans, law, &StampCtx::open(64.0), grid);
                let dot = [Span {
                    a: tap,
                    b: tap,
                    before: None,
                    before_r: 0.0,
                    last: true,
                }];
                coverage::stamp(&mut state, &dot, law, &StampCtx::open(0.0), grid);
                out.push((format!("{} x{scale}", engine.number()), probe::fnv(&state)));
            }
        }
        out
    }

    /// The spray stamps byte for byte as recorded. Pinned to one platform (the depth goes
    /// through the platform's `ln` and `exp`).
    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn the_spray_stamps_byte_identical() {
        const WANT: [(&str, u64); 9] = [
            ("1 x0.25", 0xbf9d_d34d_1ebc_dd47),
            ("1 x1", 0x7180_200c_0365_baf0),
            ("1 x4", 0x7787_cf6a_877f_0241),
            ("2 x0.25", 0x3f47_704c_ed9b_3534),
            ("2 x1", 0x75ac_e01f_cdc4_72d4),
            ("2 x4", 0x0f32_46e8_1f30_ec5e),
            ("3 x0.25", 0x32be_f75c_cfd8_1411),
            ("3 x1", 0x840d_4f64_c6d7_212a),
            ("3 x4", 0x37de_2668_f581_a899),
        ];
        let got = golden_stamps();
        let all = got.iter().fold(String::new(), |mut out, (name, hash)| {
            use std::fmt::Write as _;
            let h = format!("{hash:016x}");
            let _ = writeln!(
                out,
                "            (\"{name}\", 0x{}_{}_{}_{}),",
                &h[0..4],
                &h[4..8],
                &h[8..12],
                &h[12..16]
            );
            out
        });
        assert_eq!(got.len(), WANT.len(), "\n{all}");
        for ((name, hash), (want_name, want)) in got.iter().zip(WANT) {
            assert_eq!(name, want_name);
            assert_eq!(
                *hash, want,
                "{name} stamps differently: 0x{hash:016x}\n{all}"
            );
        }
    }
}
