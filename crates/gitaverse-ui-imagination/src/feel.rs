//! How the pen feels: the global pressure curve, the per-brush stabilizer (smoothing) and the
//! tapered ends of the ink pen. Applied to the input before a point is stored, so what is in
//! `drawing.json` is what was drawn and the file format does not change.
//!
//! - [`PressureCurve`]: a soft…firm response (a gamma: soft gives more ink for a light touch,
//!   firm needs a harder press) and a minimum, both applied to the pen's pressure before the
//!   brush maps it to width or opacity.
//! - [`Smoother`]: the stroke trails behind the pen for steadier lines. At 0 the samples are
//!   raw. Up to [`ONE_EURO_SHARE`] it is the one-euro filter alone (jitter goes, fast strokes stay
//!   responsive; the old fixed filter is the default of 20); above it a time-based lag follows
//!   the filtered pen like a pulled string. When the pen lifts, the stroke is finished to the
//!   pen's last point ([`Smoother::last_raw`]).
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
/// The longest lag of the stabilizer (smoothing 100), seconds.
pub const MAX_LAG: f32 = 0.12;

/// The stabilizer of one stroke.
#[derive(Debug, Clone, Copy)]
pub struct Smoother {
    amount: f32,
    filter: PointFilter,
    lagged: Option<(f32, f32)>,
    last_raw: Option<(f32, f32)>,
}

impl Smoother {
    /// A stabilizer for smoothing `amount` (0 to 1).
    pub fn new(amount: f32) -> Self {
        let amount = if amount.is_finite() {
            amount.clamp(0.0, 1.0)
        } else {
            ONE_EURO_SHARE
        };
        // The one-euro cutoff at rest: 1.5 Hz at the default share (the earlier fixed filter),
        // lower (smoother) above it, higher (lighter) below it.
        let cutoff = (1.5 * ONE_EURO_SHARE / amount.max(0.01)).clamp(0.3, 8.0);
        Self {
            amount,
            filter: PointFilter::new(cutoff, 0.02),
            lagged: None,
            last_raw: None,
        }
    }

    /// The smoothing amount.
    pub fn amount(&self) -> f32 {
        self.amount
    }

    /// The lag's time constant, seconds (0 up to [`ONE_EURO_SHARE`]).
    pub fn lag(&self) -> f32 {
        let over = ((self.amount - ONE_EURO_SHARE) / (1.0 - ONE_EURO_SHARE)).max(0.0);
        MAX_LAG * over.powf(1.5)
    }

    /// The smoothed position for the raw sample `p`, taken `dt` seconds after the previous one.
    pub fn push(&mut self, p: (f32, f32), dt: f32) -> (f32, f32) {
        self.last_raw = Some(p);
        if self.amount <= 0.0 {
            return p;
        }
        let filtered = self.filter.filter(p, dt);
        let tau = self.lag();
        let out = match self.lagged {
            Some(prev) if tau > 0.0 => {
                let a = 1.0 - (-dt.max(0.0) / tau).exp();
                (
                    prev.0 + (filtered.0 - prev.0) * a,
                    prev.1 + (filtered.1 - prev.1) * a,
                )
            }
            _ => filtered,
        };
        self.lagged = Some(out);
        out
    }

    /// The pen's last raw position: where the stroke is finished when the pen lifts.
    pub fn last_raw(&self) -> Option<(f32, f32)> {
        self.last_raw
    }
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
        let mut s = Smoother::new(amount);
        let mut out = (0.0, 0.0);
        for i in 0..40 {
            out = s.push((i as f32 * 8.0, 0.0), 0.008);
        }
        39.0 * 8.0 - out.0
    }

    #[test]
    fn smoothing_zero_is_raw_and_more_smoothing_trails_further() {
        let mut raw = Smoother::new(0.0);
        for p in [(1.0, 2.0), (5.5, -3.0), (100.0, 7.25)] {
            assert_eq!(raw.push(p, 0.008), p);
        }
        let (a, b, c) = (lag_after(0.0), lag_after(0.5), lag_after(1.0));
        assert_eq!(a, 0.0);
        assert!(b > a, "{b}");
        assert!(c > b * 1.5, "{c} vs {b}");
        assert_eq!(Smoother::new(ONE_EURO_SHARE).lag(), 0.0);
        assert!((Smoother::new(1.0).lag() - MAX_LAG).abs() < 1e-6);
    }

    #[test]
    fn smoothing_steadies_a_shaky_line_and_remembers_the_last_raw_point() {
        // A horizontal line with ±2 px of vertical jitter.
        let wobble = |amount: f32| {
            let mut s = Smoother::new(amount);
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
