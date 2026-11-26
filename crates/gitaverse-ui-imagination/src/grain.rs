//! The pencil's paper grain: a tileable texture fixed to the canvas, and the thresholds that
//! turn pressure into the share of the paper the graphite marks.
//!
//! The texture is 256 × 256 texels, one texel per canvas pixel, repeating. It mixes an integer
//! hash per texel (weight 0.3) with value noise on a periodic lattice of 2 texels (0.7,
//! interpolated bilinearly within its cells), then is rank-normalized so its
//! values are spread evenly over 0 to 1 (ties broken by position, so it is the same on every
//! machine): tooth about a pixel wide, without the blotches of a coarser lattice, which a
//! zoomed-in thin line showed as holes. It is sampled bilinearly at canvas coordinates
//! ([`grain_at`]), whatever the render's scale: the canvas, the live stroke, 2× exports,
//! thumbnails and the screen-resolution tiles all show the same paper. At scale 1 a pixel
//! centre is a texel centre, so a sample is one read.
//!
//! A pencil dab keeps [`FLOOR`] + (1 − [`FLOOR`]) · `smoothstep(t − w, t + w, grain)` of its
//! coverage at each pixel, `t` the threshold of its pressure ([`threshold`]) and `w` =
//! [`SOFTNESS`]: a light touch marks mostly the paper's ridges, firmer pressure fills the pits,
//! and a pit only lightens the line, it never cuts a hole through it. The thresholds are found
//! once, by bisection, so that the mean share kept ([`mean_kept`]) follows each engine's table:
//! the classic one is the mean share the paper kept before this texture (baked), so old strokes
//! keep their tone; engine 2's fills in faster (see [`ENGINE2_KEPT`]).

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
const SOLID: f32 = 0.9995;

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
fn mean_step(t: f32, w: f32) -> f32 {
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
        Engine::V2 => piecewise(&ENGINE2_KEPT, p),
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
    let table = &tables()[usize::from(engine == Engine::V2)];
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

/// Bins of the histogram of the grain between texel centres.
const FINE_BINS: usize = 1024;

/// The share of the grain sampled between texel centres (a render at another scale than 1)
/// that falls in each of [`FINE_BINS`] bins of 0 to 1: interpolation draws values towards the
/// middle, so the same threshold keeps a little more there than at the texels themselves.
fn fine_histogram() -> &'static [f32; FINE_BINS] {
    static HIST: OnceLock<Box<[f32; FINE_BINS]>> = OnceLock::new();
    HIST.get_or_init(|| {
        let mut counts = Box::new([0.0f32; FINE_BINS]);
        let sub = 4;
        let mut n = 0u32;
        for y in 0..SIDE * sub {
            for x in 0..SIDE * sub {
                let g = grain_at(
                    (x as f32 + 0.5) / sub as f32 + 0.125,
                    (y as f32 + 0.5) / sub as f32 + 0.125,
                );
                counts[((g * FINE_BINS as f32) as usize).min(FINE_BINS - 1)] += 1.0;
                n += 1;
            }
        }
        for c in &mut *counts {
            *c /= n as f32;
        }
        counts
    })
}

/// The mean of [`kept`] over the grain sampled between texel centres.
fn mean_kept_fine(t: f32, w: f32) -> f32 {
    fine_histogram()
        .iter()
        .enumerate()
        .map(|(b, share)| share * kept(t, w, (b as f32 + 0.5) / FINE_BINS as f32))
        .sum()
}

/// The thresholds between texel centres that keep the share threshold `t` keeps at the texels,
/// for `t` from −[`SOFTNESS`] to 1 + [`SOFTNESS`] in [`FINE_STEPS`] steps.
const FINE_STEPS: usize = 256;

fn fine_table() -> &'static [f32; FINE_STEPS + 1] {
    static TABLE: OnceLock<Box<[f32; FINE_STEPS + 1]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let w = SOFTNESS;
        let mut out = Box::new([0.0f32; FINE_STEPS + 1]);
        for (i, slot) in out.iter_mut().enumerate() {
            let t = -w + (1.0 + 2.0 * w) * i as f32 / FINE_STEPS as f32;
            let share = mean_kept(t, w);
            let (mut lo, mut hi) = (-2.0 * w, 1.0 + 2.0 * w);
            for _ in 0..32 {
                let mid = f32::midpoint(lo, hi);
                if mean_kept_fine(mid, w) > share {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            *slot = f32::midpoint(lo, hi);
        }
        out
    })
}

/// The threshold to use where the grain is sampled between texel centres (any render scale
/// but 1) so that a pencil dab keeps the share of the paper threshold `t` keeps at canvas
/// resolution: the tone of a line is the same at every scale.
pub(crate) fn fine_threshold(t: f32) -> f32 {
    let w = SOFTNESS;
    let x = ((t + w) / (1.0 + 2.0 * w)).clamp(0.0, 1.0) * FINE_STEPS as f32;
    let i = (x.floor() as usize).min(FINE_STEPS - 1);
    let f = x - i as f32;
    let table = fine_table();
    table[i] + (table[i + 1] - table[i]) * f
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
    fn between_texels_the_same_share_of_the_paper_is_kept() {
        for t in [-0.2, 0.0, 0.2, 0.5, 0.8, 1.1] {
            let (texels, fine) = (
                mean_kept(t, SOFTNESS),
                mean_kept_fine(fine_threshold(t), SOFTNESS),
            );
            assert!((texels - fine).abs() < 0.005, "{t}: {texels} vs {fine}");
        }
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
}
