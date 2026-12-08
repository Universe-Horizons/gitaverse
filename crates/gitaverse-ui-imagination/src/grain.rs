//! The pencil's paper: a height field fixed to the canvas, and the thresholds that turn
//! pressure into the share of the paper the graphite marks.
//!
//! The base is a tileable texture of 256 × 256 texels, one texel per canvas pixel, repeating.
//! It mixes an integer hash per texel (weight 0.3) with value noise on a periodic lattice of 2
//! texels (0.7), then is rank-normalized so its values are spread evenly over 0 to 1 (ties
//! broken by position, so it is the same on every machine). Two finer octaves of smooth value
//! noise (periods 0.5 and 0.25 canvas pixels, from an integer hash) carry the tooth seen when
//! zoomed in; the texture, at a smaller weight, varies the tooth's density from place to place.
//!
//! [`Paper`] is the field as one render scale sees it, prepared once for each scale of the
//! detail tiles (√2 steps from 0.5 to 64, scale 1 among them; [`paper`]): only the octaves at
//! least about a render pixel wide are drawn, the others widen the step instead (a pixel sees
//! their mean), and the heights are equalized over that scale's pixel centres so a threshold
//! marks the same share of the paper at every scale. A pixel keeps
//! `smoothstep(t − w, t + w, height)` of the tone: `w` is about one render pixel's change of
//! height ([`Edge::Sharp`]), so the tooth stays sharp however far the view zooms in, instead
//! of blurring into blobs. Engines 1 and 2 keep their soft step ([`SOFTNESS`]) up to canvas
//! resolution ([`Edge::Classic`]).
//!
//! Engines 1 and 2 keep [`FLOOR`] + (1 − [`FLOOR`]) of the step: a light touch marks mostly
//! the paper's ridges, firmer pressure fills the pits, and a pit only lightens the line. Their
//! mean share kept follows each engine's table (the classic one is the mean share the first
//! pencil's paper kept, baked so old strokes keep their tone; engine 2's fills in faster, see
//! [`ENGINE2_KEPT`]). Engine 3's laws are in `pencil`.

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    reason = "texel indices are wrapped to 0..256 before every cast"
)]

use std::sync::OnceLock;

use crate::model::Engine;

/// The texture's side, in texels (canvas pixels).
pub(crate) const SIDE: usize = 256;
const MASK: i32 = SIDE as i32 - 1;

/// The classic response's mean share of the paper a pencil dab marks, at pressure 0, 0.01, …,
/// 1: the mean the per-pixel grain of the first pencil kept, baked so old strokes keep their
/// tone with the new texture.
const CLASSIC_KEPT: [f32; 101] = [
    0.3451, 0.3602, 0.3753, 0.3903, 0.4053, 0.4203, 0.4353, 0.4502, 0.4651, 0.4800, 0.4947, 0.5095,
    0.5242, 0.5388, 0.5533, 0.5678, 0.5822, 0.5965, 0.6108, 0.6250, 0.6391, 0.6532, 0.6671, 0.6810,
    0.6948, 0.7084, 0.7220, 0.7354, 0.7486, 0.7616, 0.7744, 0.7870, 0.7994, 0.8115, 0.8232, 0.8347,
    0.8458, 0.8566, 0.8670, 0.8770, 0.8866, 0.8958, 0.9045, 0.9128, 0.9207, 0.9281, 0.9350, 0.9415,
    0.9476, 0.9532, 0.9584, 0.9631, 0.9675, 0.9715, 0.9751, 0.9783, 0.9812, 0.9838, 0.9861, 0.9882,
    0.9900, 0.9916, 0.9929, 0.9941, 0.9952, 0.9961, 0.9968, 0.9974, 0.9980, 0.9984, 0.9987, 0.9990,
    0.9993, 0.9995, 0.9996, 0.9997, 0.9998, 0.9999, 0.9999, 0.9999, 1.0000, 1.0000, 1.0000, 1.0000,
    1.0000, 1.0000, 1.0000, 1.0000, 1.0000, 1.0000, 1.0000, 1.0000, 1.0000, 1.0000, 1.0000, 1.0000,
    1.0000, 1.0000, 1.0000, 1.0000, 1.0000,
];

/// Engine 2's mean share of the paper a pencil dab marks, `(pressure, share)`, linear between:
/// nearly half the paper at the lightest touch, nine tenths at a writing grip (0.35), some
/// tooth left up to firm pressure, solid at full pressure.
pub(crate) const ENGINE2_KEPT: [(f32, f32); 7] = [
    (0.0, 0.45),
    (0.1, 0.55),
    (0.2, 0.70),
    (0.35, 0.88),
    (0.6, 0.94),
    (0.9, 0.97),
    (1.0, 1.0),
];

/// A share this close to 1 marks every pixel: no threshold.
pub(crate) const SOLID: f32 = 0.9995;

/// The threshold's soft half-width (paper grain units): wide enough that a pit only lightens
/// the line instead of cutting a hole in it, at every scale.
pub(crate) const SOFTNESS: f32 = 0.4;

/// An integer hash of a lattice node, 0 to 1.
fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (y as u32).wrapping_mul(0xd816_3841)
        ^ seed.wrapping_mul(0x9e37_79b9);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0xffff) as f32 / 65535.0
}

/// Value noise on a lattice of `period` texels that repeats over the texture: a node every
/// `period` texels, each texel centre interpolated bilinearly between the nodes of its cell.
fn lattice(x: usize, y: usize, period: usize, seed: u32) -> f32 {
    let nodes = (SIDE / period) as i32;
    let (cx, cy) = ((x / period) as i32, (y / period) as i32);
    let fx = ((x % period) as f32 + 0.5) / period as f32;
    let fy = ((y % period) as f32 + 0.5) / period as f32;
    let at = |i: i32, j: i32| hash(i.rem_euclid(nodes), j.rem_euclid(nodes), seed);
    let top = at(cx, cy) + (at(cx + 1, cy) - at(cx, cy)) * fx;
    let bottom = at(cx, cy + 1) + (at(cx + 1, cy + 1) - at(cx, cy + 1)) * fx;
    top + (bottom - top) * fy
}

/// The texture, row-major, built once.
fn texture() -> &'static [f32] {
    static TEXTURE: OnceLock<Box<[f32]>> = OnceLock::new();
    TEXTURE.get_or_init(|| {
        let n = SIDE * SIDE;
        let raw: Vec<f32> = (0..n)
            .map(|i| {
                let (x, y) = (i % SIDE, i / SIDE);
                0.3 * hash(x as i32, y as i32, 4) + 0.7 * lattice(x, y, 2, 1)
            })
            .collect();
        // Rank-normalized: the k-th smallest value becomes (k + 0.5) / n.
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|a, b| raw[*a].total_cmp(&raw[*b]).then(a.cmp(b)));
        let mut out = vec![0.0f32; n];
        for (rank, i) in order.into_iter().enumerate() {
            out[i] = (rank as f32 + 0.5) / n as f32;
        }
        out.into_boxed_slice()
    })
}

/// The texel at `(x, y)`, wrapped.
fn texel(t: &[f32], x: i32, y: i32) -> f32 {
    t[(y & MASK) as usize * SIDE + (x & MASK) as usize]
}

/// The paper grain at canvas point `(cx, cy)` (a pixel centre is at `i + 0.5`), 0 (a pit the
/// graphite skips) to 1 (a ridge it marks), sampled bilinearly.
pub(crate) fn grain_at(cx: f32, cy: f32) -> f32 {
    let t = texture();
    let (u, v) = (cx - 0.5, cy - 0.5);
    let (fu, fv) = (u.floor(), v.floor());
    let (fx, fy) = (u - fu, v - fv);
    let (x, y) = (fu as i32, fv as i32);
    if fx == 0.0 && fy == 0.0 {
        return texel(t, x, y);
    }
    let top = texel(t, x, y) + (texel(t, x + 1, y) - texel(t, x, y)) * fx;
    let bottom = texel(t, x, y + 1) + (texel(t, x + 1, y + 1) - texel(t, x, y + 1)) * fx;
    top + (bottom - top) * fy
}

/// 0 below `from`, 1 above `to`, eased between.
pub(crate) fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The least share of a dab's coverage a pixel keeps, however deep its pit: a pit lightens
/// the line, it never cuts a hole through a thin one.
pub(crate) const FLOOR: f32 = 0.3;

/// The share of a dab's coverage a pixel of grain `g` keeps under threshold `t`, soft over
/// ±`w`, from [`FLOOR`] to 1.
pub(crate) fn kept(t: f32, w: f32, g: f32) -> f32 {
    FLOOR + (1.0 - FLOOR) * smoothstep(t - w, t + w, g)
}

/// The mean of [`kept`] over the paper (its grain is spread evenly over 0 to 1): [`FLOOR`]
/// plus the rest times the integral of the eased step over 0 to 1.
pub(crate) fn mean_kept(t: f32, w: f32) -> f32 {
    FLOOR + (1.0 - FLOOR) * mean_step(t, w)
}

/// The integral of the eased step of [`kept`] over 0 to 1.
pub(crate) fn mean_step(t: f32, w: f32) -> f32 {
    // The antiderivative of the clamped smoothstep in its own unit.
    let phi = |u: f32| {
        if u <= 0.0 {
            0.0
        } else if u >= 1.0 {
            0.5 + (u - 1.0)
        } else {
            u * u * u - 0.5 * u * u * u * u
        }
    };
    let a = t - w;
    let span = 2.0 * w;
    span * (phi((1.0 - a) / span) - phi(-a / span))
}

/// An engine's mean share kept at pressure `p` (0 to 1).
pub(crate) fn kept_share(engine: Engine, p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    match engine {
        Engine::Classic => {
            let x = p * 100.0;
            let i = (x.floor() as usize).min(99);
            let f = x - i as f32;
            CLASSIC_KEPT[i] + (CLASSIC_KEPT[i + 1] - CLASSIC_KEPT[i]) * f
        }
        Engine::V2 | Engine::V3 | Engine::V4 => piecewise(&ENGINE2_KEPT, p),
    }
}

/// The value of a piecewise-linear table of `(x, y)` (ascending `x`) at `x`.
pub(crate) fn piecewise(table: &[(f32, f32)], x: f32) -> f32 {
    let Some(&(x0, y0)) = table.first() else {
        return 0.0;
    };
    if x <= x0 {
        return y0;
    }
    for w in table.windows(2) {
        let ((a, ya), (b, yb)) = (w[0], w[1]);
        if x <= b {
            return ya + (yb - ya) * (x - a) / (b - a);
        }
    }
    table.last().map_or(0.0, |l| l.1)
}

/// The levels of each threshold table.
const LEVELS: usize = 101;

/// The threshold whose [`mean_kept`] at the canvas softness is `share` (bisection).
fn solve(share: f32) -> f32 {
    let w = SOFTNESS;
    let (mut lo, mut hi) = (-w, 1.0 + w);
    for _ in 0..40 {
        let mid = f32::midpoint(lo, hi);
        // `mean_kept` falls as the threshold rises.
        if mean_kept(mid, w) > share {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    f32::midpoint(lo, hi)
}

/// Each engine's thresholds at pressure 0, 0.01, …, 1 (`NaN` where the paper is marked
/// solid).
fn tables() -> &'static [[f32; LEVELS]; 2] {
    static TABLES: OnceLock<[[f32; LEVELS]; 2]> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut out = [[f32::NAN; LEVELS]; 2];
        for (e, engine) in [Engine::Classic, Engine::V2].into_iter().enumerate() {
            for (i, slot) in out[e].iter_mut().enumerate() {
                let share = kept_share(engine, i as f32 / (LEVELS - 1) as f32);
                if share < SOLID {
                    *slot = solve(share);
                }
            }
        }
        out
    })
}

/// The grain threshold of a pencil dab at pressure `p` (0 to 1): pixels whose grain lies above
/// it keep the dab's coverage, those below stay bare paper. `None` where the paper is marked
/// solid (full pressure; from 0.6 with engine 2).
pub(crate) fn threshold(engine: Engine, p: f32) -> Option<f32> {
    let table = &tables()[usize::from(engine != Engine::Classic)];
    let x = p.clamp(0.0, 1.0) * (LEVELS - 1) as f32;
    let i = (x.floor() as usize).min(LEVELS - 2);
    let f = x - i as f32;
    let (a, b) = (table[i], table[i + 1]);
    if (a.is_nan() && (b.is_nan() || f == 0.0)) || (b.is_nan() && f >= 1.0) {
        return None;
    }
    // A solid level counts as the threshold that keeps every pixel.
    let solid = -SOFTNESS;
    let (a, b) = (
        if a.is_nan() { solid } else { a },
        if b.is_nan() { solid } else { b },
    );
    Some(a + (b - a) * f)
}

// ---------------------------------------------------------------------------------------------
// The paper at every render scale.
// ---------------------------------------------------------------------------------------------

/// The paper's finer octaves: `(period in canvas pixels, weight, seed)`. Smooth value noise on a
/// lattice of that period, from an integer hash; each repeats every [`NODES`] periods. The
/// half-pixel octave carries the tooth seen when zoomed in (grains a few to a pencil line's
/// width); the texture ([`BASE_WEIGHT`]) varies the tooth's density from pixel to pixel.
const OCTAVES: [(f32, f32, u32); 2] = [(0.5, 1.0, 21), (0.25, 0.4, 22)];

/// The texture's weight in the paper's height.
const BASE_WEIGHT: f32 = 0.3;

/// How much of the octaves too fine for a scale's pixels widens the tooth's transition there
/// (1: as wide as their spread; less keeps a little more contrast at the canvas's resolution).
const UNRESOLVED: f32 = 0.7;

/// The side of each octave's table of lattice nodes.
const NODES: usize = 256;
const NODE_MASK: i32 = NODES as i32 - 1;

/// The render scales the paper is prepared for: √2^k for k = −2 ..= 12 (0.5 to 64), the scales
/// of the detail tiles; scale 1 (k = 0) is the canvas, where every pixel centre is a texel's.
pub(crate) const CLASSES: usize = 15;
const FIRST_CLASS: i32 = -2;

/// Bins of the table that equalizes the paper's heights.
const CDF_BINS: usize = 2048;
/// Steps of the table from the share of the paper marked to its threshold.
const SHARES: usize = 256;

/// The least and the largest half-width of the tooth's transition (height units).
const SHARP_MIN: f32 = 0.02;
const SHARP_MAX: f32 = 0.6;

/// How a pencil's tooth turns into a step: the sharp one (a transition about one render pixel
/// wide, engine 3 at every scale and engines 1 and 2 when zoomed in), or the soft one of
/// engines 1 and 2 at canvas resolution and below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edge {
    /// Engine 3.
    Sharp,
    /// Engines 1 and 2: [`SOFTNESS`] up to scale 1, then sharpening to [`Edge::Sharp`].
    Classic,
}

/// `x` as its integer part (toward −∞) and its fraction, with casts (no library call).
#[inline]
fn split(x: f32) -> (i32, f32) {
    let i = x as i32;
    let i = if (i as f32) > x { i - 1 } else { i };
    (i, x - i as f32)
}

/// The smooth weight of fraction `f` (0 to 1).
#[inline]
fn ease(f: f32) -> f32 {
    f * f * (3.0 - 2.0 * f)
}

/// A table of `side` × `side` values (`side` a power of two), nodes at integer `(u, v)`,
/// interpolated with smooth weights (no creases between nodes), repeating.
#[inline]
fn sample(t: &[f32], side: usize, u: f32, v: f32) -> f32 {
    let mask = side as i32 - 1;
    let ((x, fx), (y, fy)) = (split(u), split(v));
    let (sx, sy) = (ease(fx), ease(fy));
    let (x0, x1) = ((x & mask) as usize, ((x + 1) & mask) as usize);
    let (r0, r1) = ((y & mask) as usize * side, ((y + 1) & mask) as usize * side);
    let top = t[r0 + x0] + (t[r0 + x1] - t[r0 + x0]) * sx;
    let bottom = t[r1 + x0] + (t[r1 + x1] - t[r1 + x0]) * sx;
    top + (bottom - top) * sy
}

/// Octave `i`'s lattice nodes, built once.
fn octave(i: usize) -> &'static [f32] {
    static TABLES: [OnceLock<Box<[f32]>>; 2] = [OnceLock::new(), OnceLock::new()];
    TABLES[i].get_or_init(|| {
        (0..NODES * NODES)
            .map(|n| {
                hash(
                    (n % NODES) as i32 & NODE_MASK,
                    (n / NODES) as i32,
                    OCTAVES[i].2,
                )
            })
            .collect()
    })
}

/// The scale of class `c`: √2^(c − 2), as the detail tiles compute it.
pub(crate) fn class_scale(c: usize) -> f32 {
    let k = c as i32 + FIRST_CLASS;
    let whole = 2f32.powi(k.div_euclid(2));
    if k.rem_euclid(2) == 1 {
        whole * std::f32::consts::SQRT_2
    } else {
        whole
    }
}

/// The class nearest render scale `scale` (in octaves; bit arithmetic, no logarithm).
#[inline]
pub(crate) fn class_of(scale: f32) -> usize {
    let b = scale.to_bits();
    let e = ((b >> 23) & 0xff) as i32 - 127;
    let m = f32::from_bits((b & 0x007f_ffff) | 0x3f80_0000);
    // 2^0.25 and 2^0.75: the geometric midpoints between √2 steps.
    let half = if m < 1.189_207_1 {
        0
    } else if m < 1.681_792_8 {
        1
    } else {
        2
    };
    ((2 * e + half).clamp(FIRST_CLASS, FIRST_CLASS + CLASSES as i32 - 1) - FIRST_CLASS) as usize
}

/// The paper as one render scale sees it: the texture with the octaves a pixel there resolves,
/// its heights equalized over that scale's pixel centres (so a threshold marks the same share
/// of the paper at every scale), and the tooth's transition about one render pixel wide.
pub(crate) struct Paper {
    base: &'static [f32],
    octaves: [&'static [f32]; 2],
    /// Each octave's weight here: its full weight once a period spans two render pixels, none
    /// below one (finer than the pixel, it would only alias).
    weights: [f32; 2],
    /// One over the largest raw height.
    inv_max: f32,
    /// The share of this scale's pixel centres below each raw height (0 to 1 in [`CDF_BINS`]).
    cdf: Box<[f32]>,
    /// The tooth's half-widths: [`Edge::Sharp`], [`Edge::Classic`].
    widths: [f32; 2],
    /// The thresholds marking each share of the paper, per edge.
    thresholds: [Box<[f32]>; 2],
}

impl Paper {
    fn build(c: usize) -> Self {
        let s = class_scale(c);
        let resolved = OCTAVES.map(|(period, _, _)| smoothstep(0.5, 1.0, period * s));
        let weights = [OCTAVES[0].1 * resolved[0], OCTAVES[1].1 * resolved[1]];
        let mut paper = Self {
            base: texture(),
            octaves: [octave(0), octave(1)],
            weights,
            inv_max: 1.0 / (BASE_WEIGHT + weights[0] + weights[1]),
            cdf: vec![0.0; CDF_BINS + 1].into_boxed_slice(),
            widths: [SHARP_MAX, SOFTNESS],
            thresholds: [Box::new([]), Box::new([])],
        };
        // This scale's pixel centres, a sparse lattice of them: every g-th pixel, g past one
        // canvas pixel, so the samples cover the texture and every phase of the lattice.
        let g = s as usize + 1;
        let side = 256;
        let at = |n: usize| ((n * g) as f32 + 0.5) / s;
        let mut counts = vec![0u32; CDF_BINS];
        // The spread of the resolved height and of the octaves left out.
        let (mut sr, mut srr, mut su, mut suu) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for j in 0..side {
            for i in 0..side {
                let (x, y) = (at(i), at(j));
                let raw = paper.raw(x, y);
                let r = raw * paper.inv_max;
                counts[((r * CDF_BINS as f32) as usize).min(CDF_BINS - 1)] += 1;
                let mut left = 0.0;
                for (k, (period, w, _)) in OCTAVES.iter().enumerate() {
                    if resolved[k] < 1.0 {
                        let f = 1.0 / period;
                        left +=
                            w * (1.0 - resolved[k]) * sample(paper.octaves[k], NODES, x * f, y * f);
                    }
                }
                sr += f64::from(raw);
                srr += f64::from(raw) * f64::from(raw);
                su += f64::from(left);
                suu += f64::from(left) * f64::from(left);
            }
        }
        let n = (side * side) as f32;
        let mut sum = 0u32;
        for (b, count) in counts.iter().enumerate() {
            paper.cdf[b] = sum as f32 / n;
            sum += count;
        }
        paper.cdf[CDF_BINS] = 1.0;
        // The mean change of height from a pixel to the next: the transition spans about one.
        let mut change = 0.0f64;
        for j in 0..side {
            for i in 0..side {
                let (x, y) = (at(i), at(j));
                let d = paper.height(x + 1.0 / s, y) - paper.height(x, y);
                change += f64::from(d.abs());
            }
        }
        let pixel = 0.5 * (change / f64::from(n)) as f32;
        // The octaves too fine for these pixels: a pixel sees their mean, so the step is spread
        // by their share of the paper's spread (a smoothstep of half-width w spreads 0.447 w;
        // the equalized height spreads 0.289).
        let nf = f64::from(n);
        let spread = |s: f64, ss: f64| ((ss / nf - (s / nf) * (s / nf)).max(0.0)).sqrt();
        let ratio = (spread(su, suu) / spread(sr, srr).max(1e-9)) as f32;
        let fine = UNRESOLVED * 0.289 * ratio / 0.447;
        let sharp = (pixel * pixel + fine * fine)
            .sqrt()
            .clamp(SHARP_MIN, SHARP_MAX);
        // Engines 1 and 2 keep their soft tooth up to the canvas's resolution and sharpen as
        // the zoom resolves the paper.
        let classic = if s <= 1.0 {
            SOFTNESS
        } else {
            sharp.max(SOFTNESS / (s * s)).min(SOFTNESS)
        };
        paper.widths = [sharp, classic];
        paper.thresholds = paper.widths.map(|w| {
            (0..=SHARES)
                .map(|i| {
                    let share = i as f32 / SHARES as f32;
                    let (mut lo, mut hi) = (-w, 1.0 + w);
                    for _ in 0..40 {
                        let mid = f32::midpoint(lo, hi);
                        if mean_step(mid, w) > share {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                    f32::midpoint(lo, hi)
                })
                .collect()
        });
        paper
    }

    /// The raw height at canvas point `(cx, cy)`: the texture (texel centres at `i + 0.5`) plus
    /// the octaves resolved here.
    #[inline]
    fn raw(&self, cx: f32, cy: f32) -> f32 {
        let mut r = BASE_WEIGHT * sample(self.base, SIDE, cx - 0.5, cy - 0.5);
        for (k, (period, _, _)) in OCTAVES.iter().enumerate() {
            let w = self.weights[k];
            if w > 0.0 {
                let f = 1.0 / period;
                r += w * sample(self.octaves[k], NODES, cx * f, cy * f);
            }
        }
        r
    }

    /// The paper's height at canvas point `(cx, cy)`, 0 (a pit) to 1 (a ridge), spread evenly
    /// over this scale's pixels.
    #[inline]
    pub(crate) fn height(&self, cx: f32, cy: f32) -> f32 {
        let x = (self.raw(cx, cy) * self.inv_max).clamp(0.0, 1.0) * CDF_BINS as f32;
        let i = (x as usize).min(CDF_BINS - 1);
        let f = x - i as f32;
        self.cdf[i] + (self.cdf[i + 1] - self.cdf[i]) * f
    }

    /// The half-width of the tooth's transition with `edge`.
    #[inline]
    pub(crate) fn width(&self, edge: Edge) -> f32 {
        self.widths[edge as usize]
    }

    /// The threshold that marks `share` of the paper (0 to 1) with `edge`.
    #[inline]
    pub(crate) fn threshold(&self, share: f32, edge: Edge) -> f32 {
        let t = &self.thresholds[edge as usize];
        let x = share.clamp(0.0, 1.0) * SHARES as f32;
        let i = (x as usize).min(SHARES - 1);
        let f = x - i as f32;
        t[i] + (t[i + 1] - t[i]) * f
    }

    /// The share of a pixel a threshold `t` marks at canvas point `(cx, cy)` with `edge`.
    #[inline]
    pub(crate) fn marked(&self, t: f32, edge: Edge, cx: f32, cy: f32) -> f32 {
        let w = self.width(edge);
        smoothstep(t - w, t + w, self.height(cx, cy))
    }

    /// The mean of [`Paper::marked`] over the paper.
    pub(crate) fn mean_marked(&self, t: f32, edge: Edge) -> f32 {
        mean_step(t, self.width(edge))
    }
}

/// The paper as render scale `scale` sees it (prepared once per class).
#[inline]
pub(crate) fn paper(scale: f32) -> &'static Paper {
    static PAPERS: [OnceLock<Paper>; CLASSES] = [const { OnceLock::new() }; CLASSES];
    let c = class_of(scale);
    PAPERS[c].get_or_init(|| Paper::build(c))
}

#[cfg(test)]
#[allow(clippy::cast_precision_loss, clippy::float_cmp, reason = "test data")]
mod tests {
    use super::*;

    /// FNV-1a over the texture's bits.
    fn texture_hash() -> u64 {
        texture().iter().fold(0xcbf2_9ce4_8422_2325, |h, v| {
            v.to_bits()
                .to_le_bytes()
                .iter()
                .fold(h, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
        })
    }

    #[test]
    fn the_texture_is_deterministic_and_evenly_spread() {
        // Integer hashing and a sort with ties broken by position: the same on every machine.
        assert_eq!(
            texture_hash(),
            0x9669_ddf2_0999_c87d,
            "0x{:016x}",
            texture_hash()
        );
        let mut deciles = [0usize; 10];
        for v in texture() {
            deciles[((v * 10.0) as usize).min(9)] += 1;
        }
        let even = (SIDE * SIDE) as f32 / 10.0;
        for d in deciles {
            assert!((d as f32 - even).abs() <= even * 0.01, "{deciles:?}");
        }
    }

    #[test]
    fn a_pixel_centre_at_scale_one_reads_one_texel_and_the_paper_repeats() {
        let t = texture();
        assert_eq!(grain_at(3.5, 7.5), t[7 * SIDE + 3]);
        assert_eq!(grain_at(3.5 + 256.0, 7.5 - 512.0), grain_at(3.5, 7.5));
        // Between texels, between their values.
        let (a, b) = (grain_at(3.5, 7.5), grain_at(4.5, 7.5));
        let mid = grain_at(4.0, 7.5);
        assert!((mid - f32::midpoint(a, b)).abs() < 1e-6);
    }

    #[test]
    fn neighbouring_texels_are_alike_like_paper_tooth() {
        // Lag-1 autocorrelation along rows: grain a few pixels wide, not per-pixel speckle.
        let t = texture();
        let m = 0.5;
        let (mut num, mut den) = (0.0f64, 0.0f64);
        for y in 0..SIDE {
            for x in 0..SIDE {
                let a = f64::from(t[y * SIDE + x] - m);
                let b = f64::from(t[y * SIDE + (x + 1) % SIDE] - m);
                num += a * b;
                den += a * a;
            }
        }
        let r = num / den;
        assert!((0.3..0.9).contains(&r), "{r}");
    }

    #[test]
    fn each_threshold_table_hits_its_share_on_the_texture() {
        let w = SOFTNESS;
        for engine in [Engine::Classic, Engine::V2] {
            for i in 0..=100 {
                let p = i as f32 / 100.0;
                let want = kept_share(engine, p);
                let got = threshold(engine, p).map_or(1.0, |t| {
                    texture().iter().map(|g| kept(t, w, *g)).sum::<f32>() / (SIDE * SIDE) as f32
                });
                assert!(
                    (got - want).abs() <= 0.005,
                    "{engine:?} {p}: {got} vs {want}"
                );
            }
        }
        assert_eq!(threshold(Engine::Classic, 1.0), None);
        assert!(threshold(Engine::Classic, 0.7).is_some());
        // Engine 2 keeps some tooth up to firm pressure; full pressure is solid.
        assert_eq!(threshold(Engine::V2, 1.0), None);
        assert!(threshold(Engine::V2, 0.8).is_some());
        assert!(threshold(Engine::V2, 0.5).is_some());
    }

    #[test]
    fn the_thresholds_fall_as_pressure_rises() {
        for engine in [Engine::Classic, Engine::V2] {
            let mut last = f32::MAX;
            for i in 0..=100 {
                let t = threshold(engine, i as f32 / 100.0).unwrap_or(-1.0);
                assert!(t <= last, "{engine:?} {i}");
                last = t;
            }
        }
    }

    #[test]
    fn the_paper_classes_are_the_detail_tiles_scales() {
        for step in 1..=12 {
            let s = crate::detail::scale_of(step);
            let c = class_of(s);
            assert_eq!(class_scale(c).to_bits(), s.to_bits(), "{step}");
            // A little off a class's scale is still that class.
            assert_eq!(class_of(s * 1.05), c);
            assert_eq!(class_of(s * 0.95), c);
        }
        assert_eq!(class_scale(class_of(1.0)), 1.0);
        assert_eq!(class_scale(class_of(0.5)), 0.5);
        assert_eq!(class_of(0.1), 0);
        assert_eq!(class_of(1000.0), CLASSES - 1);
    }

    /// Canvas points at render pixel centres of `scale`, a sparse lattice.
    fn centres(scale: f32) -> Vec<(f32, f32)> {
        let g = scale as usize + 1;
        let at = |n: usize| ((n * g + 7) as f32 + 0.5) / scale;
        (0..96)
            .flat_map(|j| (0..96).map(move |i| (at(i), at(j))))
            .collect()
    }

    #[test]
    fn the_paper_is_evenly_spread_at_every_scale() {
        for c in 0..CLASSES {
            let s = class_scale(c);
            let paper = paper(s);
            let mut deciles = [0usize; 10];
            let pts = centres(s);
            for (x, y) in &pts {
                deciles[((paper.height(*x, *y) * 10.0) as usize).min(9)] += 1;
            }
            let even = pts.len() as f32 / 10.0;
            for d in deciles {
                assert!((d as f32 - even).abs() <= even * 0.15, "{s}: {deciles:?}");
            }
            for edge in [Edge::Sharp, Edge::Classic] {
                for share in [0.1f32, 0.35, 0.7, 0.9] {
                    let t = paper.threshold(share, edge);
                    assert!((paper.mean_marked(t, edge) - share).abs() < 0.002);
                    let got = pts
                        .iter()
                        .map(|(x, y)| paper.marked(t, edge, *x, *y))
                        .sum::<f32>()
                        / pts.len() as f32;
                    assert!((got - share).abs() <= 0.02, "{s} {edge:?} {share}: {got}");
                }
            }
        }
    }

    #[test]
    fn the_tooth_sharpens_as_the_zoom_resolves_the_paper() {
        let widths: Vec<(f32, f32, f32)> = (0..CLASSES)
            .map(|c| {
                let p = paper(class_scale(c));
                (class_scale(c), p.width(Edge::Sharp), p.width(Edge::Classic))
            })
            .collect();
        for w in widths.windows(2) {
            if w[0].0 >= 2.0 {
                assert!(w[1].1 <= w[0].1 + 1e-6, "{widths:?}");
            }
            assert!(w[1].2 <= w[0].2 + 1e-6, "{widths:?}");
        }
        // About a render pixel once the paper is resolved; engines 1 and 2 keep their soft
        // tooth at canvas resolution.
        let at = |s: f32| widths.iter().find(|w| w.0 == s).unwrap();
        assert!(at(8.0).1 <= 0.1 && at(16.0).1 <= 0.06, "{widths:?}");
        assert_eq!(at(1.0).2, SOFTNESS);
        assert!(at(8.0).2 <= 0.1, "{widths:?}");
    }

    #[test]
    fn the_paper_is_the_same_on_every_machine() {
        // Integer hashes, casts and plain arithmetic only.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for s in [0.5f32, 1.0, 2.0, 4.0, 8.0, 64.0] {
            let paper = paper(s);
            for (x, y) in centres(s).into_iter().take(2000) {
                for b in paper.height(x - 300.0, y + 77.0).to_bits().to_le_bytes() {
                    h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
                }
            }
        }
        assert_eq!(h, PAPER_HASH, "0x{h:016x}");
    }

    const PAPER_HASH: u64 = 0x8941_42c6_1c7e_3c6b;
}
