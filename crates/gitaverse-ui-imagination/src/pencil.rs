//! The pencil's laws: its width and darkness over pressure, its tapers and the paper tooth it
//! leaves (the `grain` module's paper, fixed to the canvas).
//!
//! | Engine | Radius (share of half the size) | Ridge tone before the stroke opacity |
//! |---|---|---|
//! | 1 (classic) | 0.5 + 0.5p | 0.10 + 0.90·p^0.88 |
//! | 2 | 0.35 + 0.65p | through (0, 0.08), (0.1, 0.24), (0.35, 0.64), (0.6, 0.88), (1, 1) |
//! | 3, 4 | 0.40 + 0.60p | through (0, 0.12), (0.1, 0.28), (0.35, 0.46), (0.6, 0.53), (1, 0.555) |
//!
//! Engine 3 is graphite on paper: a pass never reaches black (two full-pressure passes stay
//! under 85 % dark; ink is the solid line), the paper's ridges take graphite and its pits stay
//! nearly bare, firmer pressure marks more of the paper ([`PENCIL_V3_SHARE`]), toward the
//! line's edge only the ridges take any (a broken, toothy edge), and the line thins to a point
//! where the pen lifts ([`tapers`]). The tooth is a threshold on the paper's height with a
//! transition about one render pixel wide, so it stays sharp at every zoom: the screen-resolution
//! view shows finer tooth, not magnified blobs.
//!
//! Engine 4 is engine 3 that builds up where the stroke goes over itself: within one pass of
//! the pen over a pixel the stroke keeps its strongest shade, as before, and each later pass
//! goes over the ones before as a stroke of its own would (`law::Mode::Graphite`), so a line
//! drawn over again without lifting the pen darkens with every pass, as graphite does, and
//! never reaches black faster than separate strokes do. A pass ends where the pen travelled
//! away from the pixel and came back ([`PASS_SAME`], [`PASS_NEW`]).
//!
//! Engines 1 and 2 keep their laws (the mean share of the paper marked at each pressure and
//! their darkness); the paper tooth shades only where pressure drives the opacity, softly at
//! canvas resolution as before and sharper as the zoom resolves the paper.
//!
//! Below [`GRAIN_FINE_SCALE`] the tooth is drawn as its mean over the paper.

#![allow(
    clippy::cast_possible_truncation,
    reason = "pixel coordinates of a canvas fit in i32"
)]

use crate::feel::Tapers;
use crate::grain::{self, Edge};
use crate::model::{Dynamics, Engine};

/// Engine 2's pencil darkness over pressure, `(pressure, darkness)`, linear between: a faint
/// line at the lightest touch, about two thirds dark at a writing grip (0.35), solid at full
/// pressure.
pub const PENCIL_V2_ALPHA: [(f32, f32); 5] = [
    (0.0, 0.08),
    (0.1, 0.24),
    (0.35, 0.64),
    (0.6, 0.88),
    (1.0, 1.0),
];

/// Engine 3's darkness of a paper ridge over pressure, `(pressure, darkness)`, linear between:
/// graphite, never black in one pass (two full passes compose to 1 − 0.445² = 0.80).
pub(crate) const PENCIL_V3_TONE: [(f32, f32); 5] = [
    (0.0, 0.12),
    (0.1, 0.28),
    (0.35, 0.46),
    (0.6, 0.53),
    (1.0, 0.555),
];

/// Engine 3's share of the paper marked at the line's centre over pressure, `(pressure,
/// share)`, linear between: a light touch catches a third of the paper, a writing grip most of
/// it, and a firm line fills nearly all of it (a little tooth always shows).
pub(crate) const PENCIL_V3_SHARE: [(f32, f32); 5] = [
    (0.0, 0.40),
    (0.1, 0.50),
    (0.35, 0.74),
    (0.6, 0.85),
    (1.0, 0.90),
];

/// Engine 3: the share of the tone a pit keeps at the line's centre, falling to none at
/// [`PIT_TO`] of the radius: graphite smears into the pits under the middle of the point, so a
/// light line stays one line instead of breaking into dashes, while toward the edge only the
/// ridges show.
const PIT: f32 = 0.30;
const PIT_TO: f32 = 0.85;
/// Engine 3: how far the threshold rises toward the edge, from [`EDGE_FROM`] of the radius to
/// the edge, so there only the ridges take graphite: [`EDGE_RISE`] up to a writing grip
/// ([`EDGE_FIRM_FROM`]), easing to [`EDGE_RISE_FIRM`] at full pressure, so a light line breaks
/// up at its edge and a firm one keeps a clean silhouette.
const EDGE_RISE: f32 = 0.18;
const EDGE_RISE_FIRM: f32 = 0.05;
const EDGE_FIRM_FROM: f32 = 0.4;
const EDGE_FROM: f32 = 0.55;
/// Engine 3's lift-off: the end thins to a point over this many sizes, at least
/// [`LIFT_MIN`] canvas pixels.
const LIFT_SIZES: f32 = 2.5;
const LIFT_MIN: f32 = 3.0;

/// Engine 4: where one pass of the pen over a pixel ends, in widths
/// (`law::BrushParams::pass_width`: the pencil's size, its width at full pressure, with the
/// half render pixel of antialiased edge each side). The stroke covers a pixel at the arc
/// length of the pixel's foot on the line; within one pass those arc lengths differ only by
/// the geometry of a turn: on the inside of a corner whose sides meet at an angle θ, by up to
/// the width the line marks there times cot(θ/2), and a distance `d` behind the point where a
/// hairpin turns, by 2d. A pixel the stroke covers again less than [`PASS_SAME`] widths of
/// arc after it last covered it is still in the same pass: every corner of 67° or wider (at
/// full pressure; a lighter, narrower line keeps sharper ones) and the round end of a hairpin
/// with about one width of line behind it stay one pass and render exactly as engine 3 does,
/// so a hairpin's tip shows no dark dot. From [`PASS_NEW`] widths on it is a new pass,
/// composited over the passes before as a stroke of its own would be: a hairpin's legs are
/// two passes from 1.25 widths behind the turn. In between the new pass counts in part, eased
/// in, so a retraced line darkens over half a width instead of at an edge.
pub(crate) const PASS_SAME: f32 = 1.5;
/// Engine 4: from this many widths of arc a pixel covered again is in a new pass (see
/// [`PASS_SAME`]).
pub(crate) const PASS_NEW: f32 = 2.5;

/// The classic pencil's width at zero pressure, as a share of its size (full pressure draws the
/// whole size): a light touch draws a line half as wide.
pub const PENCIL_MIN_WIDTH: f32 = 0.5;
/// The classic pencil's darkness at zero pressure; full pressure reaches 1.
pub const PENCIL_MIN_ALPHA: f32 = 0.10;
/// The exponent of the classic pencil's darkness over pressure: a little under 1, nearly
/// straight, so a writing grip still reads clearly while a light touch stays faint.
pub const PENCIL_ALPHA_EXP: f32 = 0.88;

/// Below this render scale (a page thumbnail, the spread's pictures, a layer thumbnail), one
/// pixel spans several canvas pixels of paper tooth: the pencil's grain is drawn as its average
/// over the paper (an even, lighter tone that follows pressure) instead of per pixel, where it
/// would alias into gaps and a darkness that no longer rises with pressure. Rendering only:
/// the stored strokes are the same.
pub const GRAIN_FINE_SCALE: f32 = 0.5;

/// The share of half the size the pencil's radius is at pressure `p` (0 to 1).
pub(crate) fn radius_factor(engine: Engine, p: f32) -> f32 {
    match engine {
        Engine::Classic => PENCIL_MIN_WIDTH + (1.0 - PENCIL_MIN_WIDTH) * p,
        Engine::V2 => 0.35 + 0.65 * p,
        Engine::V3 | Engine::V4 => 0.40 + 0.60 * p,
    }
}

/// The darkness of a ridge pixel at pressure `p` (0 to 1), before the stroke opacity.
pub(crate) fn tone(engine: Engine, p: f32) -> f32 {
    match engine {
        Engine::Classic => {
            (PENCIL_MIN_ALPHA + (1.0 - PENCIL_MIN_ALPHA) * p.powf(PENCIL_ALPHA_EXP)).min(1.0)
        }
        Engine::V2 => grain::piecewise(&PENCIL_V2_ALPHA, p),
        Engine::V3 | Engine::V4 => grain::piecewise(&PENCIL_V3_TONE, p),
    }
}

/// The pencil's own tapers at diameter `size`: engines 3 and 4 lift off to a point over
/// max(3, 2.5 × size) canvas pixels and touch down crisp; engines 1 and 2 none (they baked
/// theirs into their pressures).
pub(crate) fn tapers(engine: Engine, size: f32) -> Tapers {
    match engine {
        Engine::V3 | Engine::V4 => Tapers {
            start: 0.0,
            end: (LIFT_SIZES * size).max(LIFT_MIN),
        },
        Engine::Classic | Engine::V2 => Tapers::NONE,
    }
}

/// Whether a pencil stroke with `dynamics` shows the paper tooth: engines 3 and 4 always;
/// engines 1 and 2 when pressure drives the opacity.
pub(crate) fn textured(dynamics: Dynamics) -> bool {
    matches!(dynamics.engine, Engine::V3 | Engine::V4) || dynamics.pressure.opacity()
}

/// What the tooth needs to know about one pixel of a pencil stroke.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tooth {
    /// The stroke's engine.
    pub engine: Engine,
    /// The pressure after the curve at the pixel's foot on the stroke's axis.
    pub p: f32,
    /// The distance from the axis over the radius: 0 at the centre, 1 at the edge, more
    /// outside.
    pub u: f32,
    /// The canvas x of the pixel centre.
    pub cx: f32,
    /// The canvas y of the pixel centre.
    pub cy: f32,
    /// Render pixels per canvas pixel.
    pub scale: f32,
}

#[cfg(test)]
thread_local! {
    /// A test seam: draws engine 3's tone without the tooth (every pixel a ridge).
    static NO_TOOTH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with engine 3's tooth switched off on this thread (tests of the tone alone).
#[cfg(test)]
pub(crate) fn without_tooth<R>(f: impl FnOnce() -> R) -> R {
    NO_TOOTH.with(|c| c.set(true));
    let r = f();
    NO_TOOTH.with(|c| c.set(false));
    r
}

/// The darkness a pixel keeps of `tone` (0 to 1): the tone times the share of the paper's
/// tooth the pressure marks there.
#[inline]
pub(crate) fn shade(tooth: &Tooth, tone: f32) -> f32 {
    match tooth.engine {
        Engine::V3 | Engine::V4 => shade_v3(tooth, tone),
        Engine::Classic | Engine::V2 => shade_classic(tooth, tone),
    }
}

/// Engine 3: ridges take the tone, pits keep a little of it near the centre, and the threshold
/// rises toward the edge.
#[inline]
fn shade_v3(tooth: &Tooth, tone: f32) -> f32 {
    #[cfg(test)]
    if NO_TOOTH.with(std::cell::Cell::get) {
        return tone;
    }
    let u = tooth.u;
    let share = grain::piecewise(&PENCIL_V3_SHARE, tooth.p.clamp(0.0, 1.0));
    let pit = PIT * (1.0 - grain::smoothstep(0.0, PIT_TO, u));
    let firm = grain::smoothstep(EDGE_FIRM_FROM, 1.0, tooth.p.clamp(0.0, 1.0));
    let rise =
        (EDGE_RISE + (EDGE_RISE_FIRM - EDGE_RISE) * firm) * grain::smoothstep(EDGE_FROM, 1.0, u);
    let fine = tooth.scale < GRAIN_FINE_SCALE;
    let paper = grain::paper(tooth.scale.max(GRAIN_FINE_SCALE));
    let t = paper.threshold(share, Edge::Sharp) + rise;
    let marked = if fine {
        // Finer than a pixel: the paper's mean.
        paper.mean_marked(t, Edge::Sharp)
    } else {
        paper.marked(t, Edge::Sharp, tooth.cx, tooth.cy)
    };
    tone * (pit + (1.0 - pit) * marked)
}

/// Engines 1 and 2: each keeps its mean share of the paper at each pressure, with a floor
/// ([`grain::FLOOR`]) so a pit only lightens the line.
#[inline]
fn shade_classic(tooth: &Tooth, tone: f32) -> f32 {
    let kept = grain::kept_share(tooth.engine, tooth.p);
    if kept >= grain::SOLID {
        return tone;
    }
    if tooth.scale < GRAIN_FINE_SCALE {
        // The paper tooth is finer than a pixel here: its average, not a per-pixel threshold.
        return tone * kept;
    }
    let share = (kept - grain::FLOOR) / (1.0 - grain::FLOOR);
    let paper = grain::paper(tooth.scale);
    let t = paper.threshold(share, Edge::Classic);
    tone * (grain::FLOOR
        + (1.0 - grain::FLOOR) * paper.marked(t, Edge::Classic, tooth.cx, tooth.cy))
}

/// The pencil's response (pressure drives width and darkness, no tilt) with `engine` at
/// pressure `p` after the pressure curve: the radius factor (the share of half the size), the
/// darkness of a ridge pixel and the paper grain threshold (`None` where it is solid). For
/// tests and the handwriting harness.
#[doc(hidden)]
pub fn pencil_response_of(engine: Engine, p: f32) -> (f32, f32, Option<f32>) {
    let p = p.clamp(0.0, 1.0);
    (
        radius_factor(engine, p).max(0.35),
        tone(engine, p),
        grain::threshold(engine, p),
    )
}

/// The classic pencil's response at pressure `p` (see [`pencil_response_of`]).
#[doc(hidden)]
pub fn pencil_response(p: f32) -> (f32, f32, Option<f32>) {
    pencil_response_of(Engine::Classic, p)
}

/// The share of a classic pencil line's darkness that canvas pixel `(x, y)` keeps at pressure
/// `p` at canvas resolution (1 everywhere where the paper is marked solid). For tests and the
/// handwriting harness.
#[doc(hidden)]
pub fn pencil_grain_factor(p: f32, x: i32, y: i32) -> f32 {
    pencil_grain_factor_of(Engine::Classic, p, x, y)
}

/// As [`pencil_grain_factor`], with `engine`.
#[doc(hidden)]
#[allow(clippy::cast_precision_loss, reason = "canvas coordinates are small")]
pub fn pencil_grain_factor_of(engine: Engine, p: f32, x: i32, y: i32) -> f32 {
    grain::threshold(engine, p).map_or(1.0, |t| {
        grain::kept(
            t,
            grain::SOFTNESS,
            grain::grain_at(x as f32 + 0.5, y as f32 + 0.5),
        )
    })
}

#[cfg(test)]
#[allow(
    clippy::many_single_char_names,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    reason = "test data"
)]
mod tests {
    use tiny_skia::Pixmap;

    use super::*;
    use crate::law::BrushParams;
    use crate::model::{BrushKind, PressureDrives, Rgb8, Stroke, StrokePoint};
    use crate::probe::{self, alpha};
    use crate::raster::{render_stroke, render_stroke_scaled};

    fn line(size: f32, opacity: f32) -> Stroke {
        Stroke {
            brush: BrushKind::Pencil,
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

    /// One row of the classic pencil's target response (size 3, opacity 1, pressure drives
    /// both, no tilt, no taper).
    struct Target {
        p: f32,
        width: f32,
        alpha: f32,
        grain: (f32, f32),
        ink: (f32, f32),
    }

    const PENCIL_TABLE: [Target; 4] = [
        Target {
            p: 0.05,
            width: 0.525,
            alpha: 0.16,
            grain: (0.40, 0.45),
            ink: (0.10, 0.15),
        },
        Target {
            p: 0.20,
            width: 0.60,
            alpha: 0.31,
            grain: (0.65, 0.70),
            ink: (0.35, 0.45),
        },
        Target {
            p: 0.50,
            width: 0.75,
            alpha: 0.58,
            grain: (0.92, 0.96),
            ink: (1.2, 1.3),
        },
        Target {
            p: 1.00,
            width: 1.00,
            alpha: 1.00,
            grain: (1.0, 1.0),
            ink: (2.95, 3.0),
        },
    ];

    /// The mean share of a pencil line's darkness the paper keeps at pressure `p`, over a
    /// 256 × 256 block of canvas pixels.
    fn mean_grain(p: f32) -> f32 {
        let mut sum = 0.0f64;
        for y in 0..256 {
            for x in 0..256 {
                sum += f64::from(pencil_grain_factor(p, x, y));
            }
        }
        (sum / 65536.0) as f32
    }

    fn mean_darkness(p: f32) -> f32 {
        pencil_response(p).1 * mean_grain(p)
    }

    fn within(v: f32, target: f32, tolerance: f32) -> bool {
        (v - target).abs() <= target * tolerance
    }

    #[test]
    fn the_pencil_response_follows_the_table() {
        for Target {
            p, width, alpha, ..
        } in PENCIL_TABLE
        {
            let (w, a, tooth) = pencil_response(p);
            assert!(within(w, width, 0.10), "width at {p}: {w} vs {width}");
            assert!(within(a, alpha, 0.10), "alpha at {p}: {a} vs {alpha}");
            assert_eq!(tooth.is_none(), p >= 1.0, "{p}");
            let pencil = BrushParams::new(BrushKind::Pencil, 3.0);
            assert!((pencil.radius(p) - 1.5 * w).abs() < 1e-6);
            assert!((pencil.tone(p) - a).abs() < 1e-6);
        }
        let mut last = (0.0, 0.0, 0.0);
        for i in 0..=100 {
            let p = i as f32 / 100.0;
            let (w, a, _) = pencil_response(p);
            let d = mean_darkness(p);
            assert!(
                w > last.0 && a > last.1 && d > last.2,
                "{p}: {w} {a} {d} vs {last:?}"
            );
            last = (w, a, d);
        }
        let alpha = |p: f32| pencil_response(p).1;
        assert!(alpha(1.0) / alpha(0.2) >= 2.8);
        assert!(mean_darkness(1.0) / mean_darkness(0.05) >= 8.0);
        assert!(alpha(0.35) >= 0.45, "{}", alpha(0.35));
        assert!(
            within(mean_darkness(0.35), 0.35, 0.10),
            "{}",
            mean_darkness(0.35)
        );
    }

    #[test]
    fn engine_2_follows_its_table() {
        let both = BrushParams::new(BrushKind::Pencil, 2.0).with_dynamics(Dynamics {
            pressure: PressureDrives::Both,
            tilt: false,
            engine: Engine::V2,
            taper: false,
            taper_length: crate::model::TaperLength::DEFAULT,
        });
        for (p, r, a) in [
            (0.0, 0.35, 0.08),
            (0.1, 0.415, 0.24),
            (0.35, 0.5775, 0.64),
            (0.6, 0.74, 0.88),
            (1.0, 1.0, 1.0),
        ] {
            assert!(
                (both.radius(p) - r).abs() < 1e-5 && (both.tone(p) - a).abs() < 1e-5,
                "{p}"
            );
        }
    }

    #[test]
    fn the_pencil_grain_is_a_threshold_that_pressure_fills_in() {
        for (p, lo, hi) in [(0.05, 0.35, 0.5), (0.2, 0.6, 0.75), (0.5, 0.9, 1.0)] {
            let g = mean_grain(p);
            assert!(g >= lo && g <= hi, "mean grain at {p}: {g}");
        }
        for Target {
            p, grain: (lo, hi), ..
        } in PENCIL_TABLE
        {
            let g = mean_grain(p);
            assert!(
                g >= lo * 0.9 && g <= (hi * 1.1).min(1.0),
                "table grain at {p}: {g}"
            );
        }
        assert_eq!(mean_grain(1.0), 1.0);
        let factors: Vec<f32> = (0..64)
            .flat_map(|y| (0..64).map(move |x| pencil_grain_factor(0.05, x, y)))
            .collect();
        let pits = factors
            .iter()
            .filter(|f| (**f - grain::FLOOR).abs() < 1e-6)
            .count();
        assert!(pits > 64 * 64 / 4, "{pits}");
        assert!(factors.iter().all(|f| *f >= grain::FLOOR - 1e-6));
    }

    #[test]
    fn the_average_tooth_is_the_mean_of_the_paper() {
        for p in [0.05, 0.2, 0.35, 0.5] {
            let tooth = grain::threshold(Engine::Classic, p).unwrap();
            let (avg, mean) = (grain::mean_kept(tooth, grain::SOFTNESS), mean_grain(p));
            assert!((avg - mean).abs() < 0.01, "{p}: {avg} vs {mean}");
        }
    }

    /// A 160 px horizontal classic pencil line at pressure `p`: its mean ink per column away
    /// from the ends.
    fn pencil_ink(p: f32) -> f32 {
        let mut s = line(3.0, 1.0);
        s.color = Rgb8::new(0, 0, 0);
        s.points = (0..=160)
            .map(|i| StrokePoint::new(20.0 + i as f32, 50.3, p))
            .collect();
        let pm = probe::render(&s, 200, 100, 1.0);
        (40..160)
            .map(|x| probe::column_ink(&pm, x, 30, 70))
            .sum::<f32>()
            / 120.0
    }

    #[test]
    fn a_pencil_line_carries_far_more_ink_when_pressed_firmly() {
        for Target {
            p, ink: (lo, hi), ..
        } in PENCIL_TABLE
        {
            let ink = pencil_ink(p);
            assert!(
                ink >= lo * 0.9 && ink <= hi * 1.1,
                "ink per column at {p}: {ink}"
            );
        }
        let (light, writing, firm) = (pencil_ink(0.05), pencil_ink(0.2), pencil_ink(1.0));
        assert!(firm / writing >= 5.0, "{firm} / {writing}");
        assert!(light < 0.25, "{light}");
    }

    #[test]
    fn a_thumbnail_pencil_line_darkens_with_pressure_without_gaps() {
        for (engine, scale) in [Engine::Classic, Engine::V3]
            .into_iter()
            .flat_map(|e| [0.33f32, 0.2, 0.125].map(|s| (e, s)))
        {
            for y in [50.0, 50.3, 51.5] {
                let mut last = 0.0;
                for p in [0.05, 0.2, 0.35, 0.5, 1.0] {
                    let mut s = line(3.0, 1.0);
                    s.dynamics = (engine == Engine::V3).then(|| v3(PressureDrives::Both, false));
                    s.color = Rgb8::new(0, 0, 0);
                    s.points = (0..=160)
                        .map(|i| StrokePoint::new(20.0 + i as f32, y, p))
                        .collect();
                    let (w, h) = ((200.0 * scale).ceil() as u32, (100.0 * scale).ceil() as u32);
                    let mut pm = Pixmap::new(w, h).unwrap();
                    render_stroke_scaled(&mut pm, &s, scale);
                    let cols: Vec<f32> = ((40.0 * scale) as i32..(160.0 * scale) as i32)
                        .map(|x| probe::column_ink(&pm, x, 0, h as i32))
                        .collect();
                    let ink = cols.iter().sum::<f32>() / cols.len() as f32 / scale;
                    let gaps = cols.iter().filter(|c| **c < 0.02).count();
                    assert!(
                        ink > last,
                        "{engine:?} scale {scale}, y {y}, {p}: {ink} after {last}"
                    );
                    assert_eq!(gaps, 0, "{engine:?} scale {scale}, y {y}, {p}");
                    last = ink;
                }
            }
        }
    }

    #[test]
    fn the_grain_looks_the_same_at_every_scale() {
        let mut s = line(6.0, 1.0);
        s.dynamics = Some(Dynamics::default_for(BrushKind::Pencil));
        s.color = Rgb8::new(0, 0, 0);
        s.points = (0..=100)
            .map(|i| StrokePoint::new(10.0 + i as f32 * 1.8, 40.3, 0.3))
            .collect();
        let one = probe::render(&s, 200, 80, 1.0);
        let two = probe::render(&s, 400, 160, 2.0);
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for y in 30..51 {
            for x in 30..170 {
                a.push(alpha(&one, x, y));
                let sum: f32 = [(0, 0), (1, 0), (0, 1), (1, 1)]
                    .iter()
                    .map(|(dx, dy)| alpha(&two, 2 * x + dx, 2 * y + dy))
                    .sum();
                b.push(sum / 4.0);
            }
        }
        let n = a.len() as f32;
        let (ma, mb) = (a.iter().sum::<f32>() / n, b.iter().sum::<f32>() / n);
        let cov: f32 = a.iter().zip(&b).map(|(x, y)| (x - ma) * (y - mb)).sum();
        let va: f32 = a.iter().map(|x| (x - ma).powi(2)).sum();
        let vb: f32 = b.iter().map(|y| (y - mb).powi(2)).sum();
        let r = cov / (va * vb).sqrt();
        assert!(r >= 0.9, "Pearson {r}");
        assert!((mb - ma).abs() <= 0.05 * ma, "mean darkness {ma} vs {mb}");
    }

    #[test]
    fn the_pencil_grain_is_paper_tooth_not_speckle() {
        for engine in [Engine::Classic, Engine::V2] {
            for p in [0.25, 0.4] {
                let mut s = line(3.0, 1.0);
                s.dynamics = Some(Dynamics {
                    engine,
                    ..Dynamics::classic(BrushKind::Pencil)
                });
                s.points = (0..=200)
                    .map(|i| StrokePoint::new(10.0 + i as f32 * 2.0, 50.5, p))
                    .collect();
                let pm = probe::render(&s, 420, 100, 1.0);
                let core = probe::row_profile(&pm, 50, 30, 390);
                let m = core.iter().sum::<f32>() / core.len() as f32;
                let d: f32 = core.iter().map(|x| (x - m).powi(2)).sum();
                let lag: f32 = core
                    .windows(2)
                    .map(|w| (w[0] - m) * (w[1] - m))
                    .sum::<f32>()
                    / d;
                assert!((0.3..=0.8).contains(&lag), "{engine:?} {p}: {lag}");
            }
        }
    }

    #[test]
    fn a_writing_grip_pencil_line_stays_readable() {
        let mut s = line(3.0, 1.0);
        for pt in &mut s.points {
            pt.pressure = 0.35;
        }
        let p = probe::render(&s, 100, 100, 1.0);
        let darkest = probe::peak_alpha(&p, 20, 80, 40, 60);
        assert!(darkest >= 0.45, "{darkest}");
    }

    #[test]
    fn a_pencil_shades_only_when_laid_nearly_flat() {
        let mut upright = line(4.0, 1.0);
        upright.dynamics = Some(Dynamics {
            tilt: true,
            ..Dynamics::classic(BrushKind::Pencil)
        });
        let leaning = |lean: f32| {
            let mut s = upright.clone();
            for pt in &mut s.points {
                pt.tilt = Some((lean * 0.8, lean * 0.6));
            }
            s
        };
        let render = |s: &Stroke| probe::render(s, 100, 100, 1.0);
        let width = |s: &Stroke| {
            let p = render(s);
            (0..100).filter(|y| alpha(&p, 50, *y) > 8.0 / 255.0).count()
        };
        for lean in [0.3, 0.5, 0.71] {
            assert_eq!(
                render(&leaning(lean)).data(),
                render(&upright).data(),
                "{lean}"
            );
        }
        let flat = leaning(1.0);
        let (wf, wu) = (width(&flat), width(&upright));
        assert!(
            wf > wu && wf as f32 <= wu as f32 * 1.3 + 1.0,
            "{wf} vs {wu}"
        );
        let (pf, pu) = (
            alpha(&render(&flat), 50, 50),
            alpha(&render(&upright), 50, 50),
        );
        assert!(pf < pu && pf >= pu * 0.7, "{pf} vs {pu}");
        let mut classic = flat.clone();
        classic.dynamics = None;
        assert_eq!(render(&classic).data(), render(&upright).data());
    }

    #[test]
    fn an_old_pencil_stroke_with_tilt_shading_still_renders() {
        let saved = r##"{"format": "gitaverse-imagination-drawing", "version": 1, "width": 100, "height": 40, "background": "#ffffff", "layers": [{"name": "Layer 1", "visible": true, "opacity": 1, "strokes": [{"brush": "pencil", "color": "#202020", "size": 3, "opacity": 0.9, "dynamics": "both+tilt", "points": [[10, 20, 0.5, 0.55, 0.45], [40, 22, 0.6, 0.55, 0.45], [70, 20, 0.5, 0.55, 0.45]]}]}]}"##;
        let nb = crate::format::from_json(saved.as_bytes()).unwrap();
        let s = &nb.pages[0].drawing.layers[0].strokes[0];
        assert!(s.dynamics().tilt);
        let mut p = Pixmap::new(100, 40).unwrap();
        render_stroke(&mut p, s);
        let mut plain = s.clone();
        plain.dynamics = None;
        let mut q = Pixmap::new(100, 40).unwrap();
        render_stroke(&mut q, &plain);
        assert_eq!(p.data(), q.data());
        let column: Vec<f32> = (0..40).map(|y| alpha(&p, 40, y)).collect();
        let darkest = column.iter().copied().fold(0.0, f32::max);
        let inked = column.iter().filter(|a| **a > 8.0 / 255.0).count();
        let (_, ridge, _) = pencil_response(0.6);
        assert!(darkest >= 0.9 * ridge * 0.95, "{column:?}");
        assert!(darkest <= 0.9 * ridge + 0.01, "{column:?}");
        assert!(inked <= 4, "{column:?}");
    }

    #[test]
    fn a_pencil_does_not_darken_where_it_retraces_itself_and_its_dot_is_full() {
        let mut s = line(3.0, 1.0);
        s.points = [
            (20.0, 50.0),
            (80.0, 50.0),
            (20.0, 50.5),
            (50.0, 20.0),
            (50.0, 80.0),
        ]
        .into_iter()
        .map(|(x, y)| StrokePoint::new(x, y, 0.5))
        .collect();
        let p = probe::render(&s, 100, 100, 1.0);
        let mut once = line(3.0, 1.0);
        once.points = vec![
            StrokePoint::new(20.0, 50.0, 0.5),
            StrokePoint::new(80.0, 50.0, 0.5),
        ];
        let mut q = probe::render(&once, 100, 100, 1.0);
        for x in [30, 50] {
            let (over, single) = (alpha(&p, x, 50), alpha(&q, x, 50));
            assert!(
                (over - single).abs() <= 8.0 / 255.0,
                "{x}: {over} vs {single}"
            );
        }
        let mut dot = line(3.0, 1.0);
        dot.points = vec![StrokePoint::new(30.5, 50.0, 0.5)];
        let d = probe::render(&dot, 100, 100, 1.0);
        let (dot, single) = (alpha(&d, 30, 50), alpha(&q, 30, 50));
        assert!(
            (dot - single).abs() <= 2.0 / 255.0,
            "dot {dot} vs line {single}"
        );
        let single = alpha(&q, 30, 50);
        render_stroke(&mut q, &once);
        assert!(alpha(&q, 30, 50) > single);
    }

    // ------------------------------------------------------------------ engine 3

    fn v3(pressure: PressureDrives, taper: bool) -> Dynamics {
        Dynamics {
            pressure,
            tilt: false,
            engine: Engine::V3,
            taper,
            taper_length: crate::model::TaperLength::DEFAULT,
        }
    }

    /// A straight engine-3 pencil line from x 20 to 220 at y 40.3, black, a point every 2 px.
    fn v3_line(size: f32, p: f32) -> Stroke {
        let pts: Vec<(f32, f32, f32)> = (0..=100)
            .map(|i| (20.0 + i as f32 * 2.0, 40.3, p))
            .collect();
        probe::stroke_from(
            &pts,
            BrushKind::Pencil,
            size,
            v3(PressureDrives::Both, false),
        )
    }

    /// The alphas of the pixels of `pm` (at `scale`) whose centres lie between `lo` and `hi`
    /// canvas px from the axis at canvas y `axis`, per column over canvas x `x0..x1`.
    fn band(
        pm: &Pixmap,
        scale: f32,
        axis: f32,
        lo: f32,
        hi: f32,
        x0: f32,
        x1: f32,
    ) -> Vec<Vec<f32>> {
        let rows: Vec<i32> = (0..pm.height() as i32)
            .filter(|y| {
                let d = ((*y as f32 + 0.5) / scale - axis).abs();
                d >= lo && d < hi
            })
            .collect();
        ((x0 * scale) as i32..(x1 * scale) as i32)
            .map(|x| rows.iter().map(|y| alpha(pm, x, *y)).collect())
            .collect()
    }

    fn render_v3(s: &Stroke, scale: f32) -> Pixmap {
        probe::render(s, (240.0 * scale) as u32, (80.0 * scale) as u32, scale)
    }

    fn percentile(mut v: Vec<f32>, q: f32) -> f32 {
        v.sort_by(f32::total_cmp);
        v[((v.len() - 1) as f32 * q) as usize]
    }

    fn mean(v: &[f32]) -> f32 {
        v.iter().sum::<f32>() / v.len() as f32
    }

    #[test]
    fn two_full_pencil_passes_stay_graphite_grey() {
        for scale in [1.0f32, 2.0, 4.0] {
            let s = v3_line(3.0, 1.0);
            let width = 2.0 * BrushParams::of(&s).radius(1.0);
            let mut pm = render_v3(&s, scale);
            let one: Vec<f32> = band(&pm, scale, 40.3, 0.0, 0.4 * width, 40.0, 200.0).concat();
            render_stroke_scaled(&mut pm, &s, scale);
            let two: Vec<f32> = band(&pm, scale, 40.3, 0.0, 0.4 * width, 40.0, 200.0).concat();
            let (p1, p2, m2) = (
                percentile(one, 0.99),
                percentile(two.clone(), 0.99),
                mean(&two),
            );
            assert!(p1 >= 0.55, "{scale}: {p1}");
            assert!(p2 <= 0.85, "{scale}: {p2}");
            assert!(m2 <= 0.75, "{scale}: {m2}");
            let s = v3_line(3.0, 0.35);
            let width = 2.0 * BrushParams::of(&s).radius(0.35);
            let pm = render_v3(&s, scale);
            let m = mean(&band(&pm, scale, 40.3, 0.0, 0.4 * width, 40.0, 200.0).concat());
            assert!(m >= 0.30, "{scale}: {m}");
        }
    }

    #[test]
    fn the_engine_3_tooth_is_crisp_when_zoomed_in() {
        for (scale, most) in [(4.0f32, 0.35f32), (8.0, 0.35), (16.0, 0.35)] {
            let s = v3_line(3.0, 0.35);
            let law = BrushParams::of(&s);
            let width = 2.0 * law.radius(0.35);
            let ridge = law.tone(0.35);
            let pm = render_v3(&s, scale);
            let core = band(&pm, scale, 40.3, 0.0, 0.4 * width, 40.0, 120.0).concat();
            let between = core
                .iter()
                .filter(|a| **a > 0.2 * ridge && **a < 0.8 * ridge)
                .count() as f32
                / core.len() as f32;
            assert!(between <= most, "{scale}: {between}");
        }
    }

    #[test]
    fn the_engine_3_edge_is_broken_by_the_tooth() {
        for scale in [4.0f32, 8.0] {
            let s = v3_line(3.0, 0.35);
            let law = BrushParams::of(&s);
            let width = 2.0 * law.radius(0.35);
            let ridge = law.tone(0.35);
            let pm = render_v3(&s, scale);
            let outer: Vec<f32> = band(&pm, scale, 40.3, 0.35 * width, 0.5 * width, 40.0, 200.0)
                .iter()
                .map(|c| c.iter().filter(|a| **a >= 0.5 * ridge).count() as f32)
                .collect();
            let m = mean(&outer);
            let sd =
                (outer.iter().map(|c| (c - m).powi(2)).sum::<f32>() / outer.len() as f32).sqrt();
            let inner = band(&pm, scale, 40.3, 0.0, 0.25 * width, 40.0, 200.0);
            let empty = inner
                .iter()
                .filter(|c| c.iter().all(|a| *a < 0.25 * ridge))
                .count();
            assert!(sd / m >= 0.25, "{scale}: {}", sd / m);
            assert_eq!(empty, 0, "{scale}");
        }
    }

    #[test]
    fn an_engine_3_line_has_the_same_tone_at_every_scale() {
        // Lines at four sub-pixel offsets (a drawing has them all), pressure constant.
        for (size, p) in [
            (3.0f32, 0.1f32),
            (3.0, 0.35),
            (3.0, 0.6),
            (3.0, 1.0),
            (6.0, 0.1),
            (6.0, 0.35),
            (12.0, 0.2),
        ] {
            let lines: Vec<Stroke> = (0..4)
                .map(|k| {
                    let mut s = v3_line(size, p);
                    for pt in &mut s.points {
                        pt.y = 12.0 + 18.0 * k as f32 + 0.25 * k as f32;
                    }
                    s
                })
                .collect();
            // Mean darkness per canvas px over the lines' box, away from the ends.
            let mean_at = |scale: f32| {
                let mut pm = Pixmap::new((240.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
                for s in &lines {
                    render_stroke_scaled(&mut pm, s, scale);
                }
                let mut sum = 0.0;
                for y in 0..pm.height() as i32 {
                    for x in (30.0 * scale) as i32..(170.0 * scale) as i32 {
                        sum += alpha(&pm, x, y);
                    }
                }
                sum / (scale * scale)
            };
            let m1 = mean_at(1.0);
            for scale in [2.0f32, 4.0, 8.0] {
                let m = mean_at(scale);
                assert!(
                    (m - m1).abs() <= 0.05 * m1,
                    "size {size}, {p} at {scale}: {m} vs {m1}"
                );
            }
        }
    }

    #[test]
    fn old_pencil_strokes_keep_their_tone_at_every_scale() {
        // Engines 1 and 2 draw their tooth sharper when zoomed in (rendering only): the mean
        // darkness stays within 5 % of the canvas's.
        for engine in [Engine::Classic, Engine::V2] {
            for p in [0.05f32, 0.2, 0.35, 0.6] {
                let lines: Vec<Stroke> = (0..4)
                    .map(|k| {
                        let mut s = v3_line(3.0, p);
                        s.dynamics = Some(Dynamics {
                            engine,
                            ..Dynamics::classic(BrushKind::Pencil)
                        });
                        for pt in &mut s.points {
                            pt.y = 12.0 + 18.0 * k as f32 + 0.25 * k as f32;
                        }
                        s
                    })
                    .collect();
                let mean_at = |scale: f32| {
                    let mut pm =
                        Pixmap::new((240.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
                    for s in &lines {
                        render_stroke_scaled(&mut pm, s, scale);
                    }
                    let mut sum = 0.0;
                    for y in 0..pm.height() as i32 {
                        for x in (30.0 * scale) as i32..(170.0 * scale) as i32 {
                            sum += alpha(&pm, x, y);
                        }
                    }
                    sum / (scale * scale)
                };
                let m1 = mean_at(1.0);
                for scale in [std::f32::consts::SQRT_2, 2.0, 4.0, 8.0] {
                    let m = mean_at(scale);
                    assert!(
                        (m - m1).abs() <= 0.05 * m1,
                        "{engine:?} {p} at {scale}: {m} vs {m1}"
                    );
                }
            }
        }
    }

    #[test]
    fn an_engine_3_pencil_lifts_off_to_a_point() {
        let pts: Vec<(f32, f32, f32)> = (0..=50)
            .map(|i| (20.0 + i as f32 * 2.0, 40.0, 0.8))
            .collect();
        let s = probe::stroke_from(
            &pts,
            BrushKind::Pencil,
            6.0,
            v3(PressureDrives::Both, false),
        );
        let scale = 4.0;
        let pm = without_tooth(|| render_v3(&s, scale));
        let tone = BrushParams::of(&s).tone(0.8);
        let width = |x: f32| {
            probe::column_ink(&pm, (x * scale) as i32 - 1, 0, pm.height() as i32) / tone / scale
        };
        let (body, tip) = (width(60.0), width(120.0));
        assert!(tip <= 0.1 * body, "{tip} vs {body}");
        // The touch-down is not tapered.
        assert!(width(21.0) >= 0.9 * body, "{} vs {body}", width(21.0));
    }

    #[test]
    fn an_engine_3_line_darkens_and_widens_with_pressure() {
        let mut last = (0.0f32, 0.0f32, 0.0f32);
        let law =
            BrushParams::new(BrushKind::Pencil, 3.0).with_dynamics(v3(PressureDrives::Both, false));
        for i in 0..=100 {
            let p = i as f32 / 100.0;
            let s = v3_line(3.0, p);
            let pm = render_v3(&s, 1.0);
            let ink = (40..200)
                .map(|x| probe::column_ink(&pm, x, 0, 80))
                .sum::<f32>()
                / 160.0;
            let core = mean(&band(&pm, 1.0, 40.3, 0.0, 0.5, 40.0, 200.0).concat());
            let w = law.radius(p);
            assert!(
                w > last.0 && ink >= last.1 && core >= last.2,
                "{p}: {w} {ink} {core} after {last:?}"
            );
            if i == 5 {
                assert!(ink >= 0.10, "{ink}");
            }
            last = (w, ink, core);
        }
        assert!(last.1 > 1.0, "{last:?}");
    }

    #[test]
    fn an_engine_3_pressure_ramp_has_no_steps() {
        let pts: Vec<(f32, f32, f32)> = (0..=20)
            .map(|i| (40.0 + i as f32 * 20.0, 60.0, 0.2 + 0.8 * i as f32 / 20.0))
            .collect();
        let s = probe::stroke_from(
            &pts,
            BrushKind::Pencil,
            12.0,
            v3(PressureDrives::Both, false),
        );
        let law = BrushParams::of(&s);
        for scale in [1.0f32, 2.0] {
            let pm = without_tooth(|| {
                probe::render(&s, (480.0 * scale) as u32, (120.0 * scale) as u32, scale)
            });
            let slope = (law.tone(1.0) - law.tone(0.2)) / (400.0 * scale);
            let r_min = law.radius(0.2) * scale;
            let (x0, x1) = ((52.0 * scale) as i32, (410.0 * scale) as i32);
            let cy = (60.0 * scale) as i32;
            for dy in [0, (0.8 * r_min) as i32, -(0.8 * r_min) as i32] {
                let worst = probe::row_profile(&pm, cy + dy, x0, x1)
                    .windows(2)
                    .map(|w| (w[1] - w[0]).abs() - slope)
                    .fold(f32::MIN, f32::max);
                assert!(worst <= 2.0 / 255.0, "{scale}, row {dy}: {worst}");
            }
        }
    }

    /// An engine-3 pencil stroke drawn as the editor draws it while it grows (each segment
    /// for good once the law settles it, the rest as the tail) has the committed bytes.
    #[test]
    fn a_growing_engine_3_pencil_stroke_has_the_committed_bytes() {
        use crate::outline::{self, SpineWalker, StrokeCtx};
        use crate::raster::{
            LiveStyle, PixelRect, TailPart, composite_live, draw_segment, draw_tail,
        };
        use crate::smoothing::REACH;
        let paper = |w: u32, h: u32| {
            let mut p = Pixmap::new(w, h).unwrap();
            for (i, px) in p.data_mut().chunks_mut(4).enumerate() {
                let v = (i * 37 % 61) as u8;
                px.copy_from_slice(&[180 + v, 170 + v, 160 + v, 255]);
            }
            p
        };
        for (size, taper) in [(3.0f32, false), (6.0, false), (3.0, true)] {
            let pts: Vec<(f32, f32, f32)> = (0..60)
                .map(|i| {
                    let t = i as f32 / 59.0;
                    (
                        10.0 + 100.0 * t,
                        50.0 + (t * 11.0).sin() * 25.0,
                        0.05 + 0.95 * (t * 3.1).sin().abs(),
                    )
                })
                .collect();
            let stroke = probe::stroke_from(
                &pts,
                BrushKind::Pencil,
                size,
                v3(PressureDrives::Both, taper),
            );
            let law = BrushParams::of(&stroke);
            let (w, h) = (130, 100);
            let mut committed = paper(w, h);
            render_stroke(&mut committed, &stroke);
            let mut scratch = Pixmap::new(w, h).unwrap();
            let mut walker = SpineWalker::new();
            let mut drawn = 0;
            let n = stroke.points.len();
            for k in 2..=n {
                let pts = &stroke.points[..k];
                let arc = outline::arc_prefix(pts);
                let total = *arc.last().unwrap();
                let ctx = StrokeCtx {
                    points: pts,
                    arc: &arc,
                    total,
                    scale: 1.0,
                    closes: false,
                };
                while drawn + REACH.1 + 1 < k && law.settled(arc[drawn], arc[drawn + 1], total) {
                    draw_segment(&mut scratch, &mut walker, law, &ctx, drawn);
                    drawn += 1;
                }
            }
            let arc = outline::arc_prefix(&stroke.points);
            let ctx = StrokeCtx {
                points: &stroke.points,
                arc: &arc,
                total: *arc.last().unwrap(),
                scale: 1.0,
                closes: false,
            };
            assert!(drawn > 10 && drawn < n - 3, "{drawn}");
            let tail = draw_tail(
                &[TailPart {
                    law,
                    ctx,
                    walker,
                    segments: drawn..n - 1,
                    close: false,
                }],
                Some(&scratch),
                w,
                h,
            );
            let mut live = paper(w, h);
            let all = PixelRect {
                x0: 0,
                y0: 0,
                x1: w as i32,
                y1: h as i32,
            };
            composite_live(
                &mut live,
                &scratch,
                tail.as_ref(),
                all,
                LiveStyle {
                    opacity: stroke.opacity,
                    eraser: false,
                    color: stroke.color,
                    mode: law.mode(),
                },
            );
            assert!(
                live.data() == committed.data(),
                "size {size}, taper {taper}: {}",
                probe::max_diff(&live, &committed)
            );
        }
    }

    /// Hand-made spans in canvas px (scaled to render px by `scale`) with the engine-3 law.
    fn spans_of(
        knots: &[(f32, f32, f32)],
        law: BrushParams,
        scale: f32,
    ) -> Vec<crate::outline::Span> {
        use crate::outline::{Knot, Span};
        let knot = |&(x, y, p): &(f32, f32, f32)| Knot {
            x: x * scale,
            y: y * scale,
            r: law.radius(p) * scale,
            tone: law.tone(p),
            p,
            soft: 0.0,
            s: 0.0,
        };
        knots
            .windows(2)
            .enumerate()
            .map(|(i, w)| Span {
                a: knot(&w[0]),
                b: knot(&w[1]),
                before: (i > 0).then(|| [knots[i - 1].0 * scale, knots[i - 1].1 * scale]),
                before_r: 0.0,
                last: i + 2 == knots.len(),
            })
            .collect()
    }

    #[test]
    fn engine_3_pencil_goldens() {
        use crate::coverage::{StampCtx, stamp};
        use crate::raster::Grid;
        let law =
            BrushParams::new(BrushKind::Pencil, 4.0).with_dynamics(v3(PressureDrives::Both, false));
        let straight: Vec<(f32, f32, f32)> = (0..=10)
            .map(|i| (10.0 + 10.0 * i as f32, 20.3, 0.5))
            .collect();
        let curved: Vec<(f32, f32, f32)> = (0..=16)
            .map(|i| {
                let a = i as f32 / 16.0 * 3.0;
                (
                    60.0 + 35.0 * a.cos(),
                    60.0 + 35.0 * a.sin(),
                    0.2 + 0.05 * i as f32,
                )
            })
            .collect();
        let ramp: Vec<(f32, f32, f32)> = (0..=20)
            .map(|i| (10.0 + 5.0 * i as f32, 90.4, 0.05 + 0.0475 * i as f32))
            .collect();
        let mut got = Vec::new();
        for knots in [&straight, &curved, &ramp] {
            for scale in [0.25f32, 1.0, 4.0] {
                let spans = spans_of(knots, law, scale);
                let mut state =
                    Pixmap::new((120.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
                stamp(
                    &mut state,
                    &spans,
                    law,
                    &StampCtx::open(100.0),
                    Grid {
                        offset: (0, 0),
                        scale,
                    },
                );
                got.push(probe::fnv(&state));
            }
        }
        let want: [u64; 9] = GOLDENS;
        assert_eq!(
            got,
            want,
            "{}",
            got.iter()
                .map(|h| format!("0x{h:016x}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }

    /// FNV-1a of the states: straight, curved and ramp spans at scales 0.25, 1 and 4.
    const GOLDENS: [u64; 9] = [
        0x3dc3_24d3_fc24_8335,
        0xfed7_55b1_30f1_c574,
        0x9311_0ce3_72e6_629e,
        0xdf0f_4e48_883e_ece1,
        0x1d4e_9f32_a034_6c1e,
        0xc08d_a983_e1f6_d4ad,
        0xd65a_c343_fa19_8b3f,
        0x50f3_a521_daca_8a6a,
        0x5afc_e4fc_0e97_7ed0,
    ];
}
