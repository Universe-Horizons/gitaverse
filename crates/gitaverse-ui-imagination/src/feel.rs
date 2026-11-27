//! How the pen feels: the global pressure curve, the per-brush stabilizer (smoothing) and the
//! tapered ends of a stroke. The curve and the stabilizer apply to the input before a point is
//! stored, so what is in `drawing.json` is what was drawn; the taper is drawn from the stored
//! stroke's length (`"dynamics": "...+taper"`).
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
//! - [`Tapers`]: the tapered start and end of a stroke, drawn as a share of the radius by the
//!   distance from the stroke's start and end: [`TAPER_SIZES`] sizes long, never more than
//!   [`TAPER_MAX_SHARE`] of the stroke, down to a point at the tip (see `outline`).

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
/// The length of the string the stroke's heading is measured on, view pixels. The heading is
/// taken from the steadied stroke (never from one raw step), so the pen's jitter does not
/// turn it.
pub const HEADING_STRING: f32 = 1.0;
/// How far the pen must come back behind the farthest point the steadied stroke reached
/// along its heading before that counts as turning back, in multiples of the pen's measured
/// jitter (the standard deviation of its samples' noise). Also the jitter taken off a corner
/// before the leash shortens there.
pub const TURN_NOISE_FACTOR: f32 = 3.0;
/// How far the pen must come back behind the farthest point it reached itself along the
/// heading before that counts as turning back, in multiples of its measured jitter: more
/// than [`TURN_NOISE_FACTOR`], as the farthest of a run of noisy samples is itself ahead by
/// the noise. With a steady pen this catches the tip of a u at the first sample back.
pub const PEN_NOISE_FACTOR: f32 = 5.0;
/// The share of each sample in the running estimate of the pen's jitter.
const NOISE_RATE: f32 = 0.1;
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
///    view pixels of the pen. Where the pen turns back (the tip of a u, the hairpin where two
///    letters join), the stroke is put on the turning point instead, as far as the leash
///    allows, so small letters keep their tips; on a turn sharper than about 45° from the
///    stroke's heading the leash shortens (to nothing at 90°), so tight arches and corners are
///    not cut either. Both are judged against the pen's measured jitter and the heading of the
///    steadied stroke, not single raw steps: on a shaky pen about every other step points
///    backwards, and taking those for turns would let all the jitter through.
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
    /// The pen's four previous positions, view pixels (the newest first).
    recent: [Option<(f32, f32)>; 4],
    /// The running mean of the squared jitter of the pen's samples, view pixels squared.
    noise: f32,
    /// The last steadied position (after stage 1), view pixels.
    steady: Option<(f32, f32)>,
    /// A point trailing `steady` on a string of [`HEADING_STRING`]: the stroke's heading is
    /// from it to `steady`.
    anchor: Option<(f32, f32)>,
    /// The farthest the pen and the steadied stroke went along the heading since it was
    /// taken up (since the last turn, or since the heading was last lost).
    tip: Option<Tip>,
    /// Where the stroke was put on a turning point, and the heading then: no other turn is
    /// looked for until the heading turns away from it, or the pen goes on past that point
    /// (it was not a turn after all).
    turned: Option<((f32, f32), (f32, f32))>,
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
            recent: [None; 4],
            noise: 0.0,
            steady: None,
            anchor: None,
            tip: None,
            turned: None,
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
        self.measure_noise(raw);
        // Stage 1: the jitter filter, on a leash.
        let dt = if dt.is_finite() {
            dt.max(MIN_SAMPLE_INTERVAL)
        } else {
            MIN_SAMPLE_INTERVAL
        };
        let filtered = self.filter.filter(raw, dt);
        let heading = self.heading(raw);
        let mut steady = toward(
            raw,
            filtered,
            self.leash() * self.corner_share(raw, heading),
        );
        if let Some(turning) = self.turning_point(raw, heading) {
            // On the turning point, within the leash.
            steady = toward(raw, turning, self.leash());
        }
        self.filter.hold(steady);
        // The heading follows the steadied stroke on a string, so the noise of single samples
        // does not turn it.
        self.anchor = Some(match self.anchor {
            Some(a) => toward(steady, a, HEADING_STRING),
            None => steady,
        });
        self.steady = Some(steady);
        // Stage 2: the pulled string.
        let string = self.string();
        let out = match self.held {
            Some(held) if string > 0.0 => toward(steady, held, string),
            _ => steady,
        };
        self.held = Some(out);
        (out.0 / z, out.1 / z)
    }

    /// Updates the estimate of the pen's jitter with the raw sample `raw` (view pixels): the
    /// fourth difference of five samples in a row (1, -4, 6, -4, 1) is blind to any motion
    /// smooth enough to be a cubic over them, a hand's included even at a cusp (where the pen
    /// slows to a stop in time), and has 70 times the variance of the samples' noise.
    fn measure_noise(&mut self, raw: (f32, f32)) {
        if let [Some(a), Some(b), Some(c), Some(d)] = self.recent {
            let f = |r: f32, a: f32, b: f32, c: f32, d: f32| r - 4.0 * a + 6.0 * b - 4.0 * c + d;
            let e = (f(raw.0, a.0, b.0, c.0, d.0), f(raw.1, a.1, b.1, c.1, d.1));
            let v = (e.0 * e.0 + e.1 * e.1) / 140.0;
            self.noise += NOISE_RATE * (v - self.noise);
        }
        self.recent = [Some(raw), self.recent[0], self.recent[1], self.recent[2]];
    }

    /// The share of the leash kept where the pen turns a corner (view pixels): all of it up to
    /// a 45° turn from the stroke's heading, none at 90°, so tight arches and corners are not
    /// cut. The turn is judged by where the pen is from the stroke, with the pen's jitter
    /// taken off sideways (and given to it forwards), so a shaky line keeps its full leash.
    fn corner_share(&self, raw: (f32, f32), heading: Option<(f32, f32)>) -> f32 {
        let (Some(h), Some(steady)) = (heading, self.steady) else {
            return 1.0;
        };
        let v = (raw.0 - steady.0, raw.1 - steady.1);
        let jitter = TURN_NOISE_FACTOR * self.noise.sqrt();
        let across = (v.0 * h.1 - v.1 * h.0).abs() - jitter;
        if across <= 0.0 {
            return 1.0;
        }
        let along = v.0 * h.0 + v.1 * h.1 + jitter;
        let cos = along / along.hypot(across);
        (cos / 0.7).clamp(0.0, 1.0)
    }

    /// Where the pen turned back, if it just did (view pixels): the farthest it went along
    /// the stroke's heading, once it is back behind the farthest the stroke went by more than
    /// its jitter. One noisy sample neither turns the heading nor comes back that far, so the
    /// jitter filter stays on along a shaky line; at the tip of a u the stroke is put on the
    /// tip, so small letters keep their tips.
    fn turning_point(
        &mut self,
        raw: (f32, f32),
        heading: Option<(f32, f32)>,
    ) -> Option<(f32, f32)> {
        // How far `a` is ahead of `b` along `h`.
        let ahead =
            |a: (f32, f32), b: (f32, f32), h: (f32, f32)| (a.0 - b.0) * h.0 + (a.1 - b.1) * h.1;
        let Some(h) = heading else {
            self.tip = None;
            self.turned = None;
            return None;
        };
        if let Some((at, was)) = self.turned {
            if h.0 * was.0 + h.1 * was.1 < 0.0 || ahead(raw, at, was) > 0.0 {
                self.turned = None;
            } else {
                return None;
            }
        }
        let steady = self.steady.unwrap_or(raw);
        let tip = self.tip.get_or_insert(Tip {
            pen: raw,
            stroke: steady,
        });
        if ahead(raw, tip.pen, h) > 0.0 {
            tip.pen = raw;
        }
        if ahead(steady, tip.stroke, h) > 0.0 {
            tip.stroke = steady;
        }
        let sd = self.noise.sqrt();
        let behind_stroke = ahead(tip.stroke, raw, h) > (TURN_NOISE_FACTOR * sd).max(1e-3);
        let behind_pen = ahead(tip.pen, raw, h) > (PEN_NOISE_FACTOR * sd).max(1e-3);
        if behind_stroke || behind_pen {
            let at = tip.pen;
            self.tip = None;
            self.turned = Some((at, h));
            // The heading starts over from the turning point.
            self.anchor = Some(at);
            Some(at)
        } else {
            None
        }
    }

    /// The way the stroke is going (a unit vector) with the pen at `raw`: the steadied
    /// stroke's way once it has moved at least half of [`HEADING_STRING`] from where it was a
    /// string's length ago; until then (just after the stroke started or turned back) the way
    /// from there to the pen, once the pen is clear of its jitter.
    fn heading(&self, raw: (f32, f32)) -> Option<(f32, f32)> {
        let a = self.anchor?;
        let unit = |to: (f32, f32), min: f32| {
            let (dx, dy) = (to.0 - a.0, to.1 - a.1);
            let d = dx.hypot(dy);
            (d >= min && d > 0.0).then(|| (dx / d, dy / d))
        };
        let clear = (0.25 * HEADING_STRING).max(PEN_NOISE_FACTOR * self.noise.sqrt());
        self.steady
            .and_then(|s| unit(s, 0.5 * HEADING_STRING))
            .or_else(|| unit(raw, clear))
    }

    /// The pen's last raw position: where the stroke is finished when the pen lifts (at most
    /// the leash and the string away from the last smoothed point).
    pub fn last_raw(&self) -> Option<(f32, f32)> {
        self.last_raw
    }
}

/// The farthest the pen and the steadied stroke went along the heading (view pixels).
#[derive(Debug, Clone, Copy)]
struct Tip {
    pen: (f32, f32),
    stroke: (f32, f32),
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

/// How many brush sizes a pen taper is long.
pub const TAPER_SIZES: f32 = 2.5;
/// The least length of a pen taper, canvas pixels.
pub const TAPER_MIN: f32 = 3.0;
/// The largest share of a stroke's length each tapered end may take.
pub const TAPER_MAX_SHARE: f32 = 0.3;

/// The lengths of a stroke's tapered start and end, canvas pixels, before the limit by the
/// stroke's length (0: that end is not tapered). The taper is drawn: it scales the radius,
/// from 0 at the tip (a point) to the full width, so the stored pressures stay the pen's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tapers {
    /// The start's taper length.
    pub start: f32,
    /// The end's taper length.
    pub end: f32,
}

impl Tapers {
    /// No taper.
    pub const NONE: Self = Self {
        start: 0.0,
        end: 0.0,
    };

    /// The pen taper of a brush of diameter `size`: both ends over
    /// max([`TAPER_MIN`], [`TAPER_SIZES`] × size).
    pub fn pen(size: f32) -> Self {
        let l = (TAPER_SIZES * size).max(TAPER_MIN);
        Self { start: l, end: l }
    }

    /// The longer of the two at each end (the thinner wins everywhere).
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            start: self.start.max(other.start),
            end: self.end.max(other.end),
        }
    }

    /// Each end's length on a stroke of length `total`: at most [`TAPER_MAX_SHARE`] of it.
    pub fn lengths(self, total: f32) -> (f32, f32) {
        let cap = TAPER_MAX_SHARE * total.max(0.0);
        (self.start.min(cap), self.end.min(cap))
    }

    /// The share of the radius kept `s` canvas pixels along a stroke of length `total`: the
    /// thinner of the two ends' [`ease`], 1 for an end without taper and for a stroke of no
    /// length (a dot is not tapered). `end: false` leaves the end untapered (a closed stroke).
    pub fn factor(self, s: f32, total: f32, end: bool) -> f32 {
        if total <= 0.0 {
            return 1.0;
        }
        let (ls, le) = self.lengths(total);
        let mut f: f32 = 1.0;
        if ls > 1e-6 {
            f = f.min(ease(s / ls));
        }
        if end && le > 1e-6 {
            f = f.min(ease((total - s) / le));
        }
        f
    }

    /// The arc lengths at the start and at the end within which the factor can still change
    /// as the stroke grows: at the start the whole taper until [`TAPER_MAX_SHARE`] of the
    /// stroke reaches it (0 from then on), at the end the whole end taper.
    pub fn unsettled(self, total: f32) -> (f32, f32) {
        let start = if TAPER_MAX_SHARE * total >= self.start {
            0.0
        } else {
            self.start
        };
        (start, self.end)
    }
}

/// The taper's shape at `u` (0 at the tip, 1 where it meets the body; clamped): 1 − (1 − u)²,
/// steepest at the tip (slope 2) and flat where it joins the body.
pub fn ease(u: f32) -> f32 {
    let v = 1.0 - u.clamp(0.0, 1.0);
    1.0 - v * v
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
    fn the_default_filter_keeps_the_tip_of_a_cusp() {
        // Up 8 px and straight back down, slowing to a stop at the tip (like the top of a u at
        // 8 px x-height), at 200 Hz.
        let mut path = Vec::new();
        let mut y: f32 = 0.0;
        while y < 8.0 {
            path.push((10.0, 50.0 - y));
            y += (0.06 + 0.4 * (8.0 - y) / 8.0).min(8.0 - y + 0.06);
        }
        path.push((10.0, 42.0));
        let mut y: f32 = 8.0;
        while y > 0.0 {
            y -= 0.06 + 0.4 * (8.0 - y) / 8.0;
            path.push((10.0, 50.0 - y.max(0.0)));
        }
        for zoom in [1.0, 2.0] {
            let mut s = Smoother::new(ONE_EURO_SHARE, zoom);
            let top = path
                .iter()
                .map(|p| s.push(*p, 0.005).1)
                .fold(f32::MAX, f32::min);
            assert!(top - 42.0 < 0.1, "zoom {zoom}: the tip is cut to {top}");
        }
    }

    /// A deterministic standard normal sample (xorshift and Box-Muller).
    fn gauss(state: &mut u64) -> f32 {
        let mut uniform = || {
            *state ^= *state << 13;
            *state ^= *state >> 7;
            *state ^= *state << 17;
            (*state >> 40) as f32 / (1u64 << 24) as f32
        };
        let (a, b) = (uniform().max(1e-7), uniform());
        (-2.0 * a.ln()).sqrt() * (std::f32::consts::TAU * b).cos()
    }

    #[test]
    fn the_default_filter_steadies_a_slow_shaky_line() {
        // A slow straight line with sensor noise, at 200 Hz: one raw step in two points
        // backwards, which must not be taken for the pen turning back (that let all the jitter
        // through: the stroke was as shaky as the pen, about `sd` off the line). The bounds
        // are what the plain leashed filter keeps to over many noise seeds.
        for (speed, sd, most) in [
            (5.0f32, 0.25f32, 0.11f32),
            (20.0, 0.25, 0.12),
            (20.0, 0.1, 0.04),
        ] {
            for zoom in [1.0, 2.0] {
                let mut s = Smoother::new(ONE_EURO_SHARE, zoom);
                let mut seed = 0x2545_f491_4f6c_dd1d_u64;
                let (mut sum, mut n) = (0.0, 0);
                for i in 0..400 {
                    let x = 10.0 + speed * i as f32 / 200.0 + sd * gauss(&mut seed);
                    let y = 50.0 + sd * gauss(&mut seed);
                    let out = s.push((x / zoom, y / zoom), 0.005);
                    if i > 20 {
                        sum += (out.1 * zoom - 50.0).powi(2);
                        n += 1;
                    }
                }
                let rms = (sum / n as f32).sqrt();
                assert!(
                    rms <= most,
                    "{speed} px/s, sd {sd}, zoom {zoom}: {rms} px off the line"
                );
            }
        }
    }

    #[test]
    fn a_shaky_cusp_keeps_most_of_its_tip() {
        // The tip of a u drawn with a shaky pen: the turn is found above the jitter, and the
        // stroke still reaches close to the tip.
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut s = Smoother::new(ONE_EURO_SHARE, 1.0);
        let mut top = f32::MAX;
        for i in 0..=120 {
            let t = i as f32 / 120.0;
            let y = 50.0 - 8.0 * (std::f32::consts::PI * t).sin().powf(0.5);
            let p = (10.0 + 0.1 * gauss(&mut seed), y + 0.1 * gauss(&mut seed));
            top = top.min(s.push(p, 0.005).1);
        }
        assert!(top - 42.0 < 0.5, "the tip is cut to {top}");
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
    fn the_taper_eases_from_a_point_to_the_body() {
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(1.0), 1.0);
        assert_eq!(ease(2.0), 1.0);
        let h = 1e-3;
        assert!((ease(h) / h - 2.0).abs() < 0.01, "slope 2 at the tip");
        assert!((ease(1.0) - ease(1.0 - h)) / h < 0.01, "flat at the body");
        // A long stroke: each end thins over 2.5 sizes, to a point.
        let t = Tapers::pen(10.0);
        assert_eq!(
            t,
            Tapers {
                start: 25.0,
                end: 25.0
            }
        );
        assert_eq!(t.factor(0.0, 200.0, true), 0.0);
        assert_eq!(t.factor(200.0, 200.0, true), 0.0);
        assert_eq!(t.factor(25.0, 200.0, true), 1.0);
        assert_eq!(t.factor(100.0, 200.0, true), 1.0);
        assert!(t.factor(3.0, 200.0, true) < t.factor(6.0, 200.0, true));
        // Closed: the end is not tapered.
        assert_eq!(t.factor(200.0, 200.0, false), 1.0);
        // Thin pens still get a visible taper; a dot is not tapered.
        assert_eq!(Tapers::pen(1.0).start, TAPER_MIN);
        assert_eq!(t.factor(0.0, 0.0, true), 1.0);
        assert_eq!(Tapers::NONE.factor(0.0, 50.0, true), 1.0);
        assert_eq!(
            Tapers {
                start: 0.0,
                end: 9.0
            }
            .union(Tapers {
                start: 4.0,
                end: 2.0
            }),
            Tapers {
                start: 4.0,
                end: 9.0
            }
        );
    }

    #[test]
    fn a_short_stroke_keeps_its_body_and_its_taper_is_symmetric() {
        // A 10 px stem of a 6 px pen: each end takes at most 30 %, the middle stays full.
        let (total, t) = (10.0, Tapers::pen(6.0));
        assert_eq!(t.lengths(total), (3.0, 3.0));
        assert_eq!(t.factor(5.0, total, true), 1.0);
        assert_eq!(t.factor(3.0, total, true), 1.0);
        for i in 0..=100 {
            let d = i as f32 / 10.0;
            let share = t.factor(d, total, true);
            assert!(
                (share - t.factor(total - d, total, true)).abs() < 1e-5,
                "{d}"
            );
        }
    }

    #[test]
    fn a_settled_point_keeps_its_factor() {
        let t = Tapers::pen(6.0);
        for total in [4.0f32, 12.0, 25.0, 60.0, 120.0] {
            let (start, end) = t.unsettled(total);
            for i in 0..=120 {
                let d = i as f32;
                if d > total || d < start || total - d < end {
                    continue;
                }
                let now = t.factor(d, total, true);
                for more in [0.0f32, 1.0, 7.5, 40.0, 500.0] {
                    assert_eq!(
                        now,
                        t.factor(d, total + more, true),
                        "{d} of {total} + {more}"
                    );
                }
            }
        }
    }
}
