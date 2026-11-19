//! How the pen feels: the global pressure curve, the per-brush stabilizer (smoothing) and the
//! tapered ends of the ink pen. Applied to the input before a point is stored, so what is in
//! `drawing.json` is what was drawn and the file format does not change.
//!
//! - [`PressureCurve`]: a soft…firm response (a gamma: soft gives more ink for a light touch,
//!   firm needs a harder press) and a minimum, both applied to the pen's pressure before the
//!   brush maps it to width or opacity.
//! - [`Smoother`]: steadier lines that keep the shape the pen drew. At 0 the samples are raw.
//!   Up to [`ONE_EURO_SHARE`] (the default of 20) it is the one-euro filter alone, held within
//!   [`JITTER_LEASH`] view pixels of the pen (jitter goes, handwriting keeps its size and
//!   corners); above it the stroke also follows the pen on a pulled string of up to
//!   [`MAX_STRING`] view pixels. When the pen lifts, the stroke is finished to the pen's last
//!   point ([`Smoother::last_raw`]).
//! - [`taper`]: the ink pen's tapered start and end, as a pressure factor by the distance from
//!   the stroke's start or end.

use crate::smoothing::PointFilter;

/// The global pen pressure response.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PressureCurve {
    /// 0 is soft (a light touch already gives a lot), 0.5 linear, 1 firm.
    pub firmness: f32,
    /// The pressure a touch never goes below, 0 to [`MAX_MIN_PRESSURE`] (a minimum width or
    /// opacity, as a share of full pressure).
    pub min: f32,
}

/// The largest minimum the curve accepts.
pub const MAX_MIN_PRESSURE: f32 = 0.9;

impl Default for PressureCurve {
    fn default() -> Self {
        Self {
            firmness: 0.5,
            min: 0.0,
        }
    }
}

impl PressureCurve {
    /// A curve with `firmness` and `min`, clamped to their ranges.
    pub fn new(firmness: f32, min: f32) -> Self {
        Self {
            firmness: if firmness.is_finite() {
                firmness.clamp(0.0, 1.0)
            } else {
                0.5
            },
            min: if min.is_finite() {
                min.clamp(0.0, MAX_MIN_PRESSURE)
            } else {
                0.0
            },
        }
    }

    /// The curve's exponent: 1/3 when soft, 1 linear, 3 firm.
    pub fn gamma(&self) -> f32 {
        3f32.powf(2.0 * self.firmness - 1.0)
    }

    /// The pressure after the curve.
    pub fn apply(&self, pressure: f32) -> f32 {
        let p = if pressure.is_finite() {
            pressure.clamp(0.0, 1.0)
        } else {
            1.0
        };
        (self.min + (1.0 - self.min) * p.powf(self.gamma())).clamp(0.0, 1.0)
    }

    /// Whether the curve changes nothing.
    pub fn is_identity(&self) -> bool {
        (self.firmness - 0.5).abs() < 1e-6 && self.min <= 0.0
    }
}

/// The smoothing at or below which the stabilizer is the one-euro filter alone.
pub const ONE_EURO_SHARE: f32 = 0.2;
/// The farthest the one-euro filter may hold the stroke from the pen, view pixels (at
/// [`ONE_EURO_SHARE`] and above; less below it). The filter takes out the pen's sub-pixel
/// jitter; without this bound its lag at the turns of handwriting (where the pen slows down
/// and the cutoff drops to its minimum) cut every corner by several pixels and shrank small
/// writing.
pub const JITTER_LEASH: f32 = 0.75;
/// The string of the stabilizer at smoothing 100, view pixels.
pub const MAX_STRING: f32 = 16.0;
/// The shortest time the one-euro filter assumes between two samples, seconds. Samples handled
/// in a burst (several pointer events dispatched in one frame, read with the same clock time)
/// arrive 0 s apart; filtered with that interval they barely moved the stroke at all.
pub const MIN_SAMPLE_INTERVAL: f32 = 0.004;

/// The stabilizer of one stroke.
///
/// Two stages, both bounded in distance so the stroke keeps the shape the pen drew:
///
/// 1. The one-euro filter (smoothing above 0) against jitter, held within [`JITTER_LEASH`]
///    view pixels of the pen.
/// 2. Above [`ONE_EURO_SHARE`], a pulled string: the stroke stays put until the pen is
///    farther than the string's length from it, then follows on the string (a lazy brush). It
///    rounds a corner by at most the string's length and never shrinks a shape otherwise,
///    however fast or slow the pen goes, and it does not depend on when samples arrive.
///
/// Distances are in view pixels (what the hand did on the screen), whatever the zoom.
#[derive(Debug, Clone, Copy)]
pub struct Smoother {
    amount: f32,
    /// View pixels per canvas pixel.
    zoom: f32,
    filter: PointFilter,
    /// The stroke's position in view pixels (the string's end).
    held: Option<(f32, f32)>,
    last_raw: Option<(f32, f32)>,
}

impl Smoother {
    /// A stabilizer for smoothing `amount` (0 to 1) at `zoom` (view pixels per canvas pixel).
    pub fn new(amount: f32, zoom: f32) -> Self {
        let amount = if amount.is_finite() {
            amount.clamp(0.0, 1.0)
        } else {
            ONE_EURO_SHARE
        };
        let zoom = if zoom.is_finite() && zoom > 1e-3 {
            zoom
        } else {
            1.0
        };
        // The one-euro cutoff at rest: 1.5 Hz at the default share (the earlier fixed filter),
        // lower (smoother) above it, higher (lighter) below it.
        let cutoff = (1.5 * ONE_EURO_SHARE / amount.max(0.01)).clamp(0.3, 8.0);
        Self {
            amount,
            zoom,
            filter: PointFilter::new(cutoff, 0.02),
            held: None,
            last_raw: None,
        }
    }

    /// The smoothing amount.
    pub fn amount(&self) -> f32 {
        self.amount
    }

    /// How far the one-euro stage may hold the stroke from the pen, view pixels.
    pub fn leash(&self) -> f32 {
        JITTER_LEASH * (self.amount / ONE_EURO_SHARE).min(1.0)
    }

    /// The length of the pulled string, view pixels (0 up to [`ONE_EURO_SHARE`]).
    pub fn string(&self) -> f32 {
        let over = ((self.amount - ONE_EURO_SHARE) / (1.0 - ONE_EURO_SHARE)).max(0.0);
        MAX_STRING * over.powf(1.5)
    }

    /// The smoothed position for the raw sample `p` (canvas pixels), taken `dt` seconds after
    /// the previous one.
    pub fn push(&mut self, p: (f32, f32), dt: f32) -> (f32, f32) {
        self.last_raw = Some(p);
        if self.amount <= 0.0 {
            return p;
        }
        let z = self.zoom;
        let raw = (p.0 * z, p.1 * z);
        // Stage 1: the jitter filter, on a leash.
        let dt = if dt.is_finite() {
            dt.max(MIN_SAMPLE_INTERVAL)
        } else {
            MIN_SAMPLE_INTERVAL
        };
        let filtered = self.filter.filter(raw, dt);
        let steady = toward(raw, filtered, self.leash());
        self.filter.hold(steady);
        // Stage 2: the pulled string.
        let string = self.string();
        let out = match self.held {
            Some(held) if string > 0.0 => toward(steady, held, string),
            _ => steady,
        };
        self.held = Some(out);
        (out.0 / z, out.1 / z)
    }

    /// The pen's last raw position: where the stroke is finished when the pen lifts (at most
    /// the leash and the string away from the last smoothed point).
    pub fn last_raw(&self) -> Option<(f32, f32)> {
        self.last_raw
    }
}

/// `to`, moved toward `from` so that it is at most `limit` away from `from`.
fn toward(from: (f32, f32), to: (f32, f32), limit: f32) -> (f32, f32) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let d = dx.hypot(dy);
    if d <= limit || d <= 0.0 {
        return to;
    }
    let k = limit.max(0.0) / d;
    (from.0 + dx * k, from.1 + dy * k)
}

/// The ink pen's taper: the share of the pressure kept at `distance` canvas pixels from the
/// stroke's start (or end), for a brush of diameter `size`. Full after about two diameters.
pub fn taper(distance: f32, size: f32) -> f32 {
    let length = taper_length(size);
    let t = (distance / length).clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    0.2 + 0.8 * smooth
}

/// How long the ink pen's tapered ends are, canvas pixels.
pub fn taper_length(size: f32) -> f32 {
    (size * 2.0).max(6.0)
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

    #[test]
    fn the_pressure_curve_is_linear_by_default_soft_or_firm_and_has_a_floor() {
        let linear = PressureCurve::default();
        assert!(linear.is_identity());
        for p in [0.0, 0.25, 0.5, 1.0] {
            assert!((linear.apply(p) - p).abs() < 1e-6);
        }
        let soft = PressureCurve::new(0.0, 0.0);
        let firm = PressureCurve::new(1.0, 0.0);
        assert!(soft.apply(0.25) > 0.5, "{}", soft.apply(0.25));
        assert!(firm.apply(0.5) < 0.2, "{}", firm.apply(0.5));
        // Both ends stay put.
        assert_eq!(soft.apply(1.0), 1.0);
        assert_eq!(firm.apply(0.0), 0.0);
        // The minimum lifts the bottom and keeps the top.
        let floor = PressureCurve::new(0.5, 0.3);
        assert!((floor.apply(0.0) - 0.3).abs() < 1e-6);
        assert!((floor.apply(1.0) - 1.0).abs() < 1e-6);
        assert!((floor.apply(0.5) - 0.65).abs() < 1e-6);
        // Out-of-range input and settings are clamped.
        assert_eq!(PressureCurve::new(7.0, -1.0), PressureCurve::new(1.0, 0.0));
        assert_eq!(PressureCurve::new(0.5, 2.0).min, MAX_MIN_PRESSURE);
        assert_eq!(linear.apply(f32::NAN), 1.0);
        // Monotonic.
        let mut last = -1.0;
        for i in 0..=100 {
            let v = PressureCurve::new(0.8, 0.1).apply(i as f32 / 100.0);
            assert!(v >= last);
            last = v;
        }
    }

    fn lag_after(amount: f32) -> f32 {
        // A pen moving right at 1000 px/s, sampled at 125 Hz.
        let mut s = Smoother::new(amount, 1.0);
        let mut out = (0.0, 0.0);
        for i in 0..40 {
            out = s.push((i as f32 * 8.0, 0.0), 0.008);
        }
        39.0 * 8.0 - out.0
    }

    #[test]
    fn smoothing_zero_is_raw_and_more_smoothing_trails_further() {
        let mut raw = Smoother::new(0.0, 1.0);
        for p in [(1.0, 2.0), (5.5, -3.0), (100.0, 7.25)] {
            assert_eq!(raw.push(p, 0.008), p);
        }
        let (a, b, c) = (lag_after(0.0), lag_after(0.5), lag_after(1.0));
        assert_eq!(a, 0.0);
        assert!(b > a, "{b}");
        assert!(c > b * 1.5, "{c} vs {b}");
        assert_eq!(Smoother::new(ONE_EURO_SHARE, 1.0).string(), 0.0);
        assert!((Smoother::new(1.0, 1.0).string() - MAX_STRING).abs() < 1e-6);
        // The trail is bounded by the leash and the string, however fast the pen goes.
        assert!(
            b <= JITTER_LEASH + Smoother::new(0.5, 1.0).string() + 1e-3,
            "{b}"
        );
        assert!(c <= JITTER_LEASH + MAX_STRING + 1e-3, "{c}");
    }

    #[test]
    fn smoothing_steadies_a_shaky_line_and_remembers_the_last_raw_point() {
        // A horizontal line with ±2 px of vertical jitter.
        let wobble = |amount: f32| {
            let mut s = Smoother::new(amount, 1.0);
            let mut worst: f32 = 0.0;
            for i in 0..200 {
                let y = if i % 2 == 0 { 2.0 } else { -2.0 };
                let out = s.push((i as f32 * 3.0, y), 0.008);
                if i > 20 {
                    worst = worst.max(out.1.abs());
                }
            }
            (worst, s.last_raw())
        };
        let (raw, _) = wobble(0.0);
        let (smooth, last) = wobble(0.8);
        assert_eq!(raw, 2.0);
        assert!(smooth < 1.0, "{smooth}");
        assert_eq!(last, Some((199.0 * 3.0, -2.0)));
    }

    /// The farthest a smoothed sample of `path` lands from the raw one, view pixels.
    fn worst_gap(amount: f32, zoom: f32, path: &[(f32, f32)], dt: impl Fn(usize) -> f32) -> f32 {
        let mut s = Smoother::new(amount, zoom);
        let mut worst: f32 = 0.0;
        for (i, p) in path.iter().enumerate() {
            let out = s.push(*p, dt(i));
            worst = worst.max((out.0 - p.0).hypot(out.1 - p.1) * zoom);
        }
        worst
    }

    /// A small zig-zag, like handwriting: 12 canvas pixels tall, sharp turns.
    fn zigzag() -> Vec<(f32, f32)> {
        let mut path = Vec::new();
        for k in 0..6 {
            for i in 0..12 {
                let t = i as f32 / 12.0;
                let y = if k % 2 == 0 {
                    12.0 * t
                } else {
                    12.0 * (1.0 - t)
                };
                path.push((k as f32 * 6.0 + 6.0 * t, y));
            }
        }
        path
    }

    #[test]
    fn the_default_filter_stays_on_a_short_leash_at_any_timing_and_zoom() {
        let path = zigzag();
        for zoom in [0.25, 1.0, 1.84, 4.0] {
            for amount in [0.05, ONE_EURO_SHARE] {
                let leash = Smoother::new(amount, zoom).leash();
                // Steady 200 Hz samples, and bursts of four samples read at the same time.
                let steady = worst_gap(amount, zoom, &path, |_| 0.005);
                let burst = worst_gap(
                    amount,
                    zoom,
                    &path,
                    |i| if i % 4 == 0 { 0.016 } else { 0.0 },
                );
                assert!(steady <= leash + 1e-3, "zoom {zoom}: {steady} > {leash}");
                assert!(burst <= leash + 1e-3, "zoom {zoom}: {burst} > {leash}");
            }
        }
        assert!((Smoother::new(ONE_EURO_SHARE, 1.0).leash() - JITTER_LEASH).abs() < 1e-6);
        assert!(Smoother::new(0.1, 1.0).leash() < JITTER_LEASH);
    }

    #[test]
    fn the_string_bounds_the_trail_and_keeps_the_size_of_a_shape() {
        let path = zigzag();
        for amount in [0.5, 1.0] {
            let s = Smoother::new(amount, 2.0);
            let bound = s.leash() + s.string();
            let gap = worst_gap(amount, 2.0, &path, |i| if i % 3 == 0 { 0.02 } else { 0.0 });
            assert!(gap <= bound + 1e-3, "{amount}: {gap} > {bound}");
        }
        // A big circle keeps its radius (a time-based lag would pull it inwards).
        let mut s = Smoother::new(0.6, 1.0);
        let mut radius: f32 = 0.0;
        for i in 0..400 {
            let a = i as f32 / 100.0 * std::f32::consts::TAU;
            let out = s.push((100.0 * a.cos(), 100.0 * a.sin()), 0.004);
            if i > 100 {
                radius = radius.max(out.0.hypot(out.1));
            }
        }
        assert!(radius > 99.0, "{radius}");
    }

    #[test]
    fn odd_settings_and_timings_do_not_break_the_stabilizer() {
        let mut s = Smoother::new(f32::NAN, f32::NAN);
        assert_eq!(s.amount(), ONE_EURO_SHARE);
        let a = s.push((1.0, 1.0), 0.0);
        let b = s.push((2.0, 2.0), f32::INFINITY);
        assert!(a.0.is_finite() && b.0.is_finite() && b.1.is_finite());
        let mut s = Smoother::new(0.4, 0.0);
        assert!(s.push((5.0, 5.0), -1.0).0.is_finite());
    }

    #[test]
    fn the_taper_grows_from_a_point_to_full_pressure() {
        assert!((taper(0.0, 10.0) - 0.2).abs() < 1e-6);
        assert_eq!(taper(20.0, 10.0), 1.0);
        assert_eq!(taper(100.0, 10.0), 1.0);
        assert!(taper(5.0, 10.0) < taper(10.0, 10.0));
        // Thin pens still get a visible taper.
        assert_eq!(taper_length(1.0), 6.0);
    }
}
