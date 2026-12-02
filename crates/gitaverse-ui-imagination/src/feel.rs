//! How the pen feels: the global pressure curve, the per-brush stabilizer (smoothing) and the
//! tapered ends of a stroke. The curve and the stabilizer apply to the input before a point is
//! stored, so what is in `drawing.json` is what was drawn; the taper is drawn from the stored
//! stroke's length (`"dynamics": "...+taper"`).
//!
//! - [`PressureCurve`]: a soft…firm response (a gamma: soft gives more ink for a light touch,
//!   firm needs a harder press), a minimum and a top (the pen pressure that counts as full
//!   pressure), all applied to the pen's pressure before the brush maps it to width or
//!   opacity.
//! - [`HandPressures`]: how a hand presses, measured while it draws (the pen's pressures from
//!   the bodies of a session's strokes), and [`PressureCurve::fitted`], the curve that puts
//!   that hand's usual pressure at half and its firmest at full.
//! - [`Smoother`]: the stabilizer's part that follows the pen sample by sample. At 0 the
//!   samples are raw. Up to [`ONE_EURO_SHARE`] (the default of 20) it is the one-euro filter
//!   alone, held within [`JITTER_LEASH`] view pixels of the pen (jitter goes, handwriting
//!   keeps its size and corners); above it the stroke also follows the pen on a pulled string
//!   of up to [`MAX_STRING`] view pixels. When the pen lifts, the stroke is finished to the
//!   pen's last point ([`Smoother::last_raw`]). With classic smoothing (a brush's option)
//!   that is the whole stabilizer; by default the averaging one then steadies the stored
//!   points along the stroke ([`crate::steady`]).
//! - [`Tapers`]: the tapered start and end of a stroke, drawn as a share of the radius by the
//!   distance from the stroke's start and end: the stroke's [`TaperLength`] long ([`TAPER_SIZES`]
//!   sizes by default), never more than [`TAPER_MAX_SHARE`] of the stroke, down to a point at
//!   the tip (see `outline`).

use crate::model::{TaperLength, UNIT_DECIMALS, quantize};
use crate::smoothing::PointFilter;

/// The global pen pressure response.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PressureCurve {
    /// 0 is soft (a light touch already gives a lot), 0.5 linear, 1 firm.
    pub firmness: f32,
    /// The pressure a touch never goes below, 0 to [`MAX_MIN_PRESSURE`] (a minimum width or
    /// opacity, as a share of full pressure).
    pub min: f32,
    /// The pen pressure that counts as full pressure, [`MIN_TOP_PRESSURE`] to 1 (1, the
    /// default, is the pen's whole range). The pen's pressure is divided by it and cut at 1
    /// before the gamma, so a light hand that never presses past it still reaches full width
    /// and opacity.
    pub top: f32,
}

/// The largest minimum the curve accepts.
pub const MAX_MIN_PRESSURE: f32 = 0.9;
/// The lowest pen pressure the curve accepts as full pressure ([`PressureCurve::top`]).
pub const MIN_TOP_PRESSURE: f32 = 0.3;
/// The curve's exponent at its soft end (firmness 0).
pub const MIN_GAMMA: f32 = 1.0 / 3.0;
/// The curve's exponent at its firm end (firmness 1).
pub const MAX_GAMMA: f32 = 3.0;

impl Default for PressureCurve {
    fn default() -> Self {
        Self {
            firmness: 0.5,
            min: 0.0,
            top: 1.0,
        }
    }
}

impl PressureCurve {
    /// A curve with `firmness` and `min`, clamped to their ranges, over the pen's whole range
    /// (a top of 1; see [`Self::with_top`]).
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
            top: 1.0,
        }
    }

    /// The curve with `top` as the pen pressure that counts as full pressure, clamped to
    /// [`MIN_TOP_PRESSURE`] to 1 (1 when it is not a number).
    #[must_use]
    pub fn with_top(self, top: f32) -> Self {
        Self {
            top: if top.is_finite() {
                top.clamp(MIN_TOP_PRESSURE, 1.0)
            } else {
                1.0
            },
            ..self
        }
    }

    /// The curve's exponent: 1/3 when soft, 1 linear, 3 firm.
    pub fn gamma(&self) -> f32 {
        3f32.powf(2.0 * self.firmness - 1.0)
    }

    /// The firmness whose [`Self::gamma`] is `gamma`, clamped to the slider's range (0 for
    /// [`MIN_GAMMA`] and below, 1 for [`MAX_GAMMA`] and above; 0.5, linear, when it is not a
    /// number).
    pub fn firmness_for(gamma: f32) -> f32 {
        if gamma.is_nan() {
            return 0.5;
        }
        if gamma <= MIN_GAMMA {
            return 0.0;
        }
        if gamma >= MAX_GAMMA {
            return 1.0;
        }
        // gamma = 3 ^ (2 × firmness − 1).
        (0.5 + 0.5 * gamma.ln() / MAX_GAMMA.ln()).clamp(0.0, 1.0)
    }

    /// The pressure after the curve.
    pub fn apply(&self, pressure: f32) -> f32 {
        let p = if pressure.is_finite() {
            pressure.clamp(0.0, 1.0)
        } else {
            1.0
        };
        // Over the pen's whole range (the default) the pressure is taken as it is, to the bit.
        let top = self.top.clamp(MIN_TOP_PRESSURE, 1.0);
        let p = if top < 1.0 { (p / top).min(1.0) } else { p };
        (self.min + (1.0 - self.min) * p.powf(self.gamma())).clamp(0.0, 1.0)
    }

    /// Whether the curve changes nothing.
    pub fn is_identity(&self) -> bool {
        (self.firmness - 0.5).abs() < 1e-6 && self.min <= 0.0 && self.top >= 1.0
    }

    /// The curve that fits the hand that drew `hand`, keeping the minimum `min`; `None` while
    /// `hand` holds fewer than [`FIT_MIN_SAMPLES`] pressures (too little drawing to tell).
    ///
    /// - The **top** is the hand's firmest usual pressure, the [`FIT_TOP_QUANTILE`] quantile
    ///   (all but the firmest half percent of its samples lie at or below it), plus
    ///   [`FIT_TOP_HEADROOM`], so the firmest press that hand usually makes draws just under
    ///   full width. It is kept within [`MIN_TOP_PRESSURE`] to 1, and from [`FIT_TOP_SNAP`] up
    ///   (at the three decimals it is rounded to) it is 1: a hand that reaches the top of the
    ///   pen's range keeps the whole range.
    /// - The **gamma** puts the hand's median pressure at half pressure after the curve:
    ///   `(median / top) ^ gamma = 1/2`, so `gamma = ln 1/2 / ln (median / top)`, kept within
    ///   the slider's range ([`MIN_GAMMA`] to [`MAX_GAMMA`]). A hand whose median is the top
    ///   itself (it presses at one pressure) gets the firm end.
    ///
    /// The firmness and the top are rounded to the three decimals the settings keep, so the
    /// curve fitted is the curve that comes back after a restart. The fit is a pure function
    /// of the counts in `hand`: the same strokes give the same curve.
    pub fn fitted(hand: &HandPressures, min: f32) -> Option<Self> {
        if hand.len() < FIT_MIN_SAMPLES {
            return None;
        }
        let median = hand.quantile(0.5)?;
        let reach = hand.quantile(FIT_TOP_QUANTILE)?;
        // Rounded first, so the whole range is kept from exactly `FIT_TOP_SNAP` up.
        let top = quantize(
            (reach + FIT_TOP_HEADROOM).clamp(MIN_TOP_PRESSURE, 1.0),
            UNIT_DECIMALS,
        );
        let top = if top >= FIT_TOP_SNAP { 1.0 } else { top };
        // The median as a share of the range up to the top.
        let share = median / top;
        let gamma = if share >= 1.0 {
            MAX_GAMMA
        } else if share <= 0.0 {
            MIN_GAMMA
        } else {
            (0.5f32.ln() / share.ln()).clamp(MIN_GAMMA, MAX_GAMMA)
        };
        let firmness = quantize(Self::firmness_for(gamma), UNIT_DECIMALS);
        Some(Self::new(firmness, min).with_top(top))
    }
}

/// The fewest pressures [`PressureCurve::fitted`] fits a curve to: about two seconds of
/// drawing with a pen that sends 200 samples a second (a few words).
pub const FIT_MIN_SAMPLES: usize = 300;
/// The quantile of a hand's pressures that [`PressureCurve::fitted`] takes as its firmest
/// usual press: the firmest half percent (a slip, a blob) does not count.
pub const FIT_TOP_QUANTILE: f32 = 0.995;
/// What [`PressureCurve::fitted`] adds to the firmest usual press to get the top: the room
/// left above it, so that press is not flattened at full width.
pub const FIT_TOP_HEADROOM: f32 = 0.03;
/// From this top up, [`PressureCurve::fitted`] keeps the pen's whole range (a top of 1).
pub const FIT_TOP_SNAP: f32 = 0.97;
/// A stroke needs at least this many pen samples for its body to count as how the hand
/// presses ([`HandPressures::add_stroke`]): a tap or a dot says little.
pub const HAND_STROKE_MIN: usize = 20;
/// The share of a stroke's samples, in percent, left out of its body at each end
/// ([`HandPressures::add_stroke`]): where the pen lands and lifts, its pressure rises from
/// nothing and falls back, whatever the hand's grip.
pub const HAND_BODY_MARGIN: usize = 15;
/// The steps [`HandPressures`] tells apart between no pressure and full pressure: 0.001 each,
/// the precision a stored point keeps its pressure in.
const HAND_STEPS: u16 = 1000;
/// The pressure levels of [`HandPressures`]: one for each step, and one for no pressure.
const HAND_LEVELS: usize = HAND_STEPS as usize + 1;

/// How a hand presses: the pen's pressures before the curve, taken from the bodies of the
/// strokes it drew, as a count for each pressure level (steps of 0.001). It is a measure of
/// the hand, not of a drawing: the view keeps one for the session, in memory only, and
/// [`PressureCurve::fitted`] turns it into a curve.
#[derive(Clone, PartialEq, Eq)]
pub struct HandPressures {
    counts: [u32; HAND_LEVELS],
    total: usize,
}

impl Default for HandPressures {
    fn default() -> Self {
        Self {
            counts: [0; HAND_LEVELS],
            total: 0,
        }
    }
}

impl std::fmt::Debug for HandPressures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HandPressures")
            .field("samples", &self.total)
            .field("median", &self.quantile(0.5))
            .finish_non_exhaustive()
    }
}

impl HandPressures {
    /// No pressures yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many pressures were counted.
    pub fn len(&self) -> usize {
        self.total
    }

    /// Whether no pressure was counted yet.
    pub fn is_empty(&self) -> bool {
        self.total == 0
    }

    /// How many more pressures [`PressureCurve::fitted`] needs before it fits a curve (0 when
    /// there are enough).
    pub fn missing(&self) -> usize {
        FIT_MIN_SAMPLES.saturating_sub(self.total)
    }

    /// Counts one pen pressure (before the curve; clamped to 0 to 1). A value that is not a
    /// number is left out; returns whether it was counted.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a level from 0 to 1000"
    )]
    pub fn add(&mut self, pressure: f32) -> bool {
        if pressure.is_nan() {
            return false;
        }
        let level = (f64::from(pressure.clamp(0.0, 1.0)) * f64::from(HAND_STEPS)).round() as usize;
        let Some(count) = self.counts.get_mut(level) else {
            return false;
        };
        *count = count.saturating_add(1);
        self.total = self.total.saturating_add(1);
        true
    }

    /// Counts the body of one stroke and returns how many pressures that was. `pressures` are
    /// the stroke's pen pressures in the order they came, from where the pen landed to where
    /// it lifted: only what the pen itself reported with pressure, not values simulated or
    /// repeated for a missed sample.
    ///
    /// The body is what lies strictly between [`HAND_BODY_MARGIN`] percent and 100 less that
    /// of the way from the first sample to the last, counted in samples (a pen sends them at
    /// an even rate, so that is the middle 70 % of the stroke's time). A stroke of fewer than
    /// [`HAND_STROKE_MIN`] samples counts nothing.
    pub fn add_stroke(&mut self, pressures: &[f32]) -> usize {
        if pressures.len() < HAND_STROKE_MIN {
            return 0;
        }
        let last = pressures.len() - 1;
        let (from, to) = (HAND_BODY_MARGIN * last, (100 - HAND_BODY_MARGIN) * last);
        let mut added = 0;
        for (i, pressure) in pressures.iter().enumerate() {
            if i * 100 > from && i * 100 < to && self.add(*pressure) {
                added += 1;
            }
        }
        added
    }

    /// The pressure at quantile `q` (0 to 1) of what was counted: linear between the two
    /// nearest ranks, as the scorecard's percentiles. `None` when nothing was counted or `q`
    /// is not a number.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "ranks up to a count of pen samples, levels from 0 to 1000, a pressure from 0 to 1"
    )]
    pub fn quantile(&self, q: f32) -> Option<f32> {
        let last = self.total.checked_sub(1)?;
        if q.is_nan() {
            return None;
        }
        let rank = f64::from(q.clamp(0.0, 1.0)) * last as f64;
        let below = (rank.floor() as usize).min(last);
        let above = (below + 1).min(last);
        // The levels at the two ranks: the counts are walked once.
        let (mut seen, mut at_below, mut at_above) = (0usize, None, None);
        for (level, count) in self.counts.iter().enumerate() {
            seen = seen.saturating_add(*count as usize);
            if at_below.is_none() && seen > below {
                at_below = Some(level);
            }
            if seen > above {
                at_above = Some(level);
                break;
            }
        }
        let (lo, hi) = (at_below? as f64, at_above? as f64);
        let level = lo + (rank - below as f64) * (hi - lo);
        Some((level / f64::from(HAND_STEPS)) as f32)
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

/// The stabilizer of one stroke, as far as it follows the pen sample by sample (by default
/// the averaging stabilizer then steadies the stored points along the stroke, see
/// [`crate::steady`]; with classic smoothing it does not).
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

/// How many brush sizes a pen taper is long by default ([`TaperLength::DEFAULT`]: what every
/// stroke had before the length was a setting).
pub const TAPER_SIZES: f32 = 2.5;
/// The least length of a pen taper, canvas pixels.
pub const TAPER_MIN: f32 = 3.0;
/// The largest share of a stroke's length each tapered end may take.
pub const TAPER_MAX_SHARE: f32 = 0.3;

/// The lengths of a stroke's tapered start and end, canvas pixels, before the limit by the
/// stroke's length (0: that end is not tapered). The taper is drawn: it scales the radius,
/// from 0 at the tip (a point) to the full width, so it is not in the stored pressures.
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
    /// max([`TAPER_MIN`], `length` × size), `length` being the stroke's [`TaperLength`]
    /// (2.5 sizes by default).
    pub fn pen(size: f32, length: TaperLength) -> Self {
        let l = (length.sizes() * size).max(TAPER_MIN);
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

    #[test]
    fn a_top_of_one_is_the_curve_as_it_was_to_the_bit() {
        // The curve before it had a top, for every level of a 16-bit pen.
        let before = |firmness: f32, min: f32, p: f32| {
            let gamma = 3f32.powf(2.0 * firmness - 1.0);
            (min + (1.0 - min) * p.powf(gamma)).clamp(0.0, 1.0)
        };
        for (firmness, min) in [
            (0.5, 0.0),
            (0.0, 0.0),
            (1.0, 0.0),
            (0.813, 0.15),
            (0.3, 0.9),
        ] {
            let curve = PressureCurve::new(firmness, min);
            assert_eq!(curve.top, 1.0);
            assert_eq!(curve, curve.with_top(1.0));
            for level in 0..=u16::MAX {
                let p = f32::from(level) / 65_535.0;
                assert_eq!(
                    curve.apply(p).to_bits(),
                    before(firmness, min, p).to_bits(),
                    "firmness {firmness}, minimum {min}, pressure {p}"
                );
            }
        }
        // The linear curve gives every pressure back as it came.
        let linear = PressureCurve::default();
        assert_eq!(linear.top, 1.0);
        assert!(linear.is_identity());
        for level in 0..=u16::MAX {
            let p = f32::from(level) / 65_535.0;
            assert_eq!(linear.apply(p).to_bits(), p.to_bits());
        }
    }

    #[test]
    fn the_top_is_the_pen_pressure_that_counts_as_full() {
        // A light hand that never passes 0.6: 0.6 and above are full pressure, and the range
        // below is spread over the whole response.
        let light = PressureCurve::default().with_top(0.6);
        assert!(!light.is_identity());
        assert_eq!(light.apply(0.0), 0.0);
        assert!((light.apply(0.15) - 0.25).abs() < 1e-6);
        assert!((light.apply(0.3) - 0.5).abs() < 1e-6);
        assert_eq!(light.apply(0.6), 1.0);
        assert_eq!(light.apply(0.8), 1.0);
        assert_eq!(light.apply(1.0), 1.0);
        assert_eq!(light.apply(f32::NAN), 1.0);
        // The gamma and the minimum work on the pressure after the top.
        let shaped = PressureCurve::new(1.0, 0.2).with_top(0.5);
        assert_eq!((shaped.firmness, shaped.min, shaped.top), (1.0, 0.2, 0.5));
        assert!((shaped.apply(0.25) - (0.2 + 0.8 * 0.125)).abs() < 1e-6);
        assert!((shaped.apply(0.0) - 0.2).abs() < 1e-6);
        assert!((shaped.apply(0.5) - 1.0).abs() < 1e-6);
        // It stays within its range; not a number is the pen's whole range.
        assert_eq!(linear_with(0.1).top, MIN_TOP_PRESSURE);
        assert_eq!(linear_with(-3.0).top, MIN_TOP_PRESSURE);
        assert_eq!(linear_with(7.0).top, 1.0);
        assert_eq!(linear_with(f32::NAN).top, 1.0);
        assert_eq!(linear_with(f32::INFINITY).top, 1.0);
        // Monotonic, and never past full, for every top.
        for top in [MIN_TOP_PRESSURE, 0.45, 0.628, 0.97, 1.0] {
            let curve = PressureCurve::new(0.8, 0.1).with_top(top);
            let mut last = -1.0;
            for i in 0..=1000 {
                let v = curve.apply(i as f32 / 1000.0);
                assert!(v >= last && (0.1..=1.0).contains(&v), "top {top}: {v}");
                last = v;
            }
            assert!((curve.apply(top) - 1.0).abs() < 1e-6, "top {top}");
        }
        // A curve whose top was written past its range still gives a pressure.
        for top in [0.0, -1.0, 9.0, f32::NAN] {
            let odd = PressureCurve {
                top,
                ..PressureCurve::default()
            };
            for p in [0.0, 0.2, 1.0] {
                assert!((0.0..=1.0).contains(&odd.apply(p)), "top {top}: {p}");
            }
        }
    }

    fn linear_with(top: f32) -> PressureCurve {
        PressureCurve::default().with_top(top)
    }

    #[test]
    fn the_firmness_of_a_gamma_is_the_sliders_position() {
        for firmness in [0.0, 0.2, 0.5, 0.813, 1.0] {
            let gamma = PressureCurve::new(firmness, 0.0).gamma();
            assert!(
                (PressureCurve::firmness_for(gamma) - firmness).abs() < 1e-6,
                "{firmness}"
            );
        }
        assert_eq!(PressureCurve::firmness_for(1.0), 0.5);
        // Past the slider's ends: its ends.
        assert_eq!(PressureCurve::firmness_for(13.5), 1.0);
        assert_eq!(PressureCurve::firmness_for(0.01), 0.0);
        assert_eq!(PressureCurve::firmness_for(0.0), 0.0);
        assert_eq!(PressureCurve::firmness_for(-2.0), 0.0);
        assert_eq!(PressureCurve::firmness_for(f32::INFINITY), 1.0);
        assert_eq!(PressureCurve::firmness_for(f32::NAN), 0.5);
        assert!((MIN_GAMMA - PressureCurve::new(0.0, 0.0).gamma()).abs() < 1e-6);
        assert!((MAX_GAMMA - PressureCurve::new(1.0, 0.0).gamma()).abs() < 1e-6);
    }

    #[test]
    fn a_hand_is_measured_on_the_bodies_of_its_strokes() {
        let mut hand = HandPressures::new();
        assert!(hand.is_empty());
        assert_eq!((hand.len(), hand.missing()), (0, FIT_MIN_SAMPLES));
        assert_eq!(hand.quantile(0.5), None);
        // A stroke that lands at 0.1, draws at 0.6 and lifts at 0.1: only what it drew at
        // counts (100 samples: the 70 strictly between 15 % and 85 % of the way).
        let stroke: Vec<f32> = (0..100)
            .map(|i| if (15..85).contains(&i) { 0.6 } else { 0.1 })
            .collect();
        assert_eq!(hand.add_stroke(&stroke), 70);
        assert_eq!((hand.len(), hand.missing()), (70, FIT_MIN_SAMPLES - 70));
        assert_eq!(hand.quantile(0.0), Some(0.6));
        assert_eq!(hand.quantile(1.0), Some(0.6));
        // 19 samples are a tap or a dot: nothing. 20 count their middle 14, and 41 the 27 the
        // scorecard's body has for 41 evenly spaced points.
        assert_eq!(hand.add_stroke(&[0.9; 19]), 0);
        assert_eq!(hand.len(), 70);
        assert_eq!(HandPressures::new().add_stroke(&[0.9; 20]), 14);
        assert_eq!(HandPressures::new().add_stroke(&[0.9; 21]), 13);
        assert_eq!(HandPressures::new().add_stroke(&[0.9; 41]), 27);
        assert_eq!(HandPressures::new().add_stroke(&[]), 0);
        // Which samples: the ends of a ramp from 0 to 1 over 101 samples are left out.
        let ramp: Vec<f32> = (0..=100).map(|i| i as f32 / 100.0).collect();
        let mut body = HandPressures::new();
        assert_eq!(body.add_stroke(&ramp), 69);
        assert_eq!(body.quantile(0.0), Some(0.16));
        assert_eq!(body.quantile(0.5), Some(0.5));
        assert_eq!(body.quantile(1.0), Some(0.84));
    }

    #[test]
    fn a_hands_pressures_are_counted_in_steps_of_a_thousandth() {
        let mut hand = HandPressures::new();
        // Quantiles are linear between the two nearest ranks.
        for p in [0.4, 0.1, 0.3, 0.2] {
            assert!(hand.add(p));
        }
        let close = |q: f32, expected: f32| {
            let got = hand.quantile(q).unwrap();
            assert!((got - expected).abs() < 1e-6, "{q}: {got}");
        };
        close(0.5, 0.25);
        close(0.1, 0.13);
        close(0.9, 0.37);
        close(0.0, 0.1);
        close(1.0, 0.4);
        // Past the ends is the ends; not a number is nothing.
        close(-1.0, 0.1);
        close(2.0, 0.4);
        assert_eq!(hand.quantile(f32::NAN), None);
        // A pressure is kept at the three decimals a stroke stores; one out of range is the
        // nearest end, and one that is not a number is left out.
        let mut fine = HandPressures::new();
        assert!(fine.add(0.705_96));
        assert_eq!(fine.quantile(0.5), Some(0.706));
        let mut ends = HandPressures::new();
        assert!(ends.add(-0.5) && ends.add(1.5) && ends.add(f32::INFINITY));
        assert!(!ends.add(f32::NAN));
        assert_eq!(ends.len(), 3);
        assert_eq!(
            (ends.quantile(0.0), ends.quantile(1.0)),
            (Some(0.0), Some(1.0))
        );
        // The order pressures come in does not matter: two hands with the same counts are
        // the same hand.
        let mut other = HandPressures::new();
        for p in [0.1, 0.2, 0.3, 0.4] {
            other.add(p);
        }
        assert_eq!(hand, other);
        assert!(format!("{hand:?}").contains("samples: 4"));
    }

    /// A hand that drew `n` pressures spread evenly from `lo` to `hi`.
    fn hand(n: usize, lo: f32, hi: f32) -> HandPressures {
        let mut hand = HandPressures::new();
        for i in 0..n {
            hand.add(lo + (hi - lo) * i as f32 / (n.max(2) - 1) as f32);
        }
        hand
    }

    #[test]
    fn the_fit_puts_the_usual_pressure_at_half_and_the_firmest_at_full() {
        // Too little drawing says nothing.
        assert_eq!(PressureCurve::fitted(&HandPressures::new(), 0.0), None);
        assert_eq!(
            PressureCurve::fitted(&hand(FIT_MIN_SAMPLES - 1, 0.2, 0.6), 0.0),
            None
        );
        // A light hand, from 0.2 to 0.6: its firmest usual press (0.598) plus the headroom is
        // the top, and its median of 0.4 lands at half pressure.
        let light = hand(FIT_MIN_SAMPLES, 0.2, 0.6);
        let curve = PressureCurve::fitted(&light, 0.0).unwrap();
        assert_eq!(curve.top, 0.628);
        assert_eq!(curve.min, 0.0);
        let gamma = 0.5f32.ln() / (0.4f32 / 0.628).ln();
        assert!((curve.gamma() - gamma).abs() < 0.005, "{}", curve.gamma());
        assert!(
            (curve.apply(0.4) - 0.5).abs() < 0.002,
            "{}",
            curve.apply(0.4)
        );
        // The firmest press draws just under full, anything past the top at full: a hand that
        // never passes 0.6 reaches full width.
        assert!(
            (0.9..1.0).contains(&curve.apply(0.598)),
            "{}",
            curve.apply(0.598)
        );
        assert_eq!(curve.apply(0.628), 1.0);
        assert_eq!(curve.apply(1.0), 1.0);
        // The minimum stays what it was, and the median then lands halfway above it.
        let floored = PressureCurve::fitted(&light, 0.2).unwrap();
        assert_eq!(
            (floored.min, floored.top, floored.firmness),
            (0.2, curve.top, curve.firmness)
        );
        assert!((floored.apply(0.4) - 0.6).abs() < 0.002);
        // What is fitted is on the grid the settings keep, so it survives a save.
        for v in [curve.firmness, curve.top] {
            assert_eq!(v, quantize(v, UNIT_DECIMALS));
        }
        // The same strokes give the same curve.
        assert_eq!(PressureCurve::fitted(&light.clone(), 0.0), Some(curve));
    }

    #[test]
    fn the_fit_keeps_the_pens_whole_range_for_a_hand_that_uses_it() {
        // A hand whose body pressures have the sheet's median of 0.706 and reach full
        // pressure: the whole range, and a gamma of ln 1/2 / ln 0.706 = 1.991 (firmness 0.813).
        let mut heavy = hand(4000, 0.412, 1.0);
        assert_eq!(heavy.quantile(0.5), Some(0.706));
        let curve = PressureCurve::fitted(&heavy, 0.0).unwrap();
        assert_eq!((curve.top, curve.firmness), (1.0, 0.813));
        assert!((curve.gamma() - 1.991).abs() < 0.005, "{}", curve.gamma());
        assert!((curve.apply(0.706) - 0.5).abs() < 0.002);
        // A few presses far firmer than usual (under half a percent of the samples: a slip,
        // a blob) hardly move the top; one in a hundred are part of how the hand presses.
        let mut light = hand(1000, 0.2, 0.5);
        let before = PressureCurve::fitted(&light, 0.0).unwrap();
        assert_eq!(before.top, 0.528);
        for _ in 0..4 {
            light.add(1.0);
        }
        let slips = PressureCurve::fitted(&light, 0.0).unwrap();
        assert!((slips.top - before.top).abs() < 0.005, "{}", slips.top);
        for _ in 0..6 {
            light.add(1.0);
        }
        assert_eq!(PressureCurve::fitted(&light, 0.0).unwrap().top, 1.0);
        // A hand whose firmest usual press is 0.94 or more keeps the whole range (the top is
        // 1 from 0.97 up); just under it, the top is that press plus the headroom.
        let reaching = |firmest: f32| {
            let mut hand = hand(990, 0.5, 0.5);
            for _ in 0..10 {
                hand.add(firmest);
            }
            assert_eq!(hand.quantile(FIT_TOP_QUANTILE), Some(firmest));
            PressureCurve::fitted(&hand, 0.0).unwrap().top
        };
        assert_eq!(reaching(0.939), 0.969);
        assert_eq!(reaching(0.94), 1.0);
        assert_eq!(reaching(0.97), 1.0);
        // A hand that presses harder still is as firm as the slider goes.
        for _ in 0..4000 {
            heavy.add(0.95);
        }
        let firmest = PressureCurve::fitted(&heavy, 0.0).unwrap();
        assert_eq!((firmest.top, firmest.firmness), (1.0, 1.0));
    }

    #[test]
    fn the_fit_stays_within_the_sliders_range_for_an_odd_hand() {
        // One pressure all along: the top just above it, and the firm end (the median is
        // nearly the top itself).
        let one = hand(500, 0.6, 0.6);
        let curve = PressureCurve::fitted(&one, 0.0).unwrap();
        assert_eq!((curve.top, curve.firmness), (0.63, 1.0));
        // Full pressure all along: the median is the top.
        let full = PressureCurve::fitted(&hand(500, 1.0, 1.0), 0.0).unwrap();
        assert_eq!((full.top, full.firmness), (1.0, 1.0));
        // The lightest hand: the top never goes below its least.
        let faint = PressureCurve::fitted(&hand(500, 0.02, 0.1), 0.0).unwrap();
        assert_eq!(faint.top, MIN_TOP_PRESSURE);
        assert!((faint.gamma() - 0.5f32.ln() / (0.06f32 / 0.3).ln()).abs() < 0.005);
        // A hand that mostly rests at nearly nothing and sometimes presses fully: the soft
        // end.
        let mut resting = hand(900, 0.01, 0.03);
        for _ in 0..100 {
            resting.add(1.0);
        }
        let soft = PressureCurve::fitted(&resting, 0.0).unwrap();
        assert_eq!((soft.top, soft.firmness), (1.0, 0.0));
        // No pressure at all (nothing a pen reports while it draws): still a curve.
        let none = PressureCurve::fitted(&hand(500, 0.0, 0.0), 0.0).unwrap();
        assert_eq!((none.top, none.firmness), (MIN_TOP_PRESSURE, 0.0));
        // The minimum is clamped as everywhere.
        assert_eq!(
            PressureCurve::fitted(&one, 7.0).unwrap().min,
            MAX_MIN_PRESSURE
        );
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
        let t = Tapers::pen(10.0, TaperLength::DEFAULT);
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
        assert_eq!(Tapers::pen(1.0, TaperLength::DEFAULT).start, TAPER_MIN);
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
        let (total, t) = (10.0, Tapers::pen(6.0, TaperLength::DEFAULT));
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
    fn a_taper_is_as_long_as_its_length_says() {
        let length = |sizes: f32| TaperLength::from_sizes(sizes).unwrap();
        // The default is what every taper was before the length was a setting, whatever the
        // brush: 2.5 sizes, and at least 3 canvas pixels.
        for size in [0.5f32, 1.0, 1.2, 3.0, 6.0, 24.0, 100.0, 500.0] {
            let before = (2.5 * size).max(3.0);
            assert_eq!(
                Tapers::pen(size, TaperLength::DEFAULT),
                Tapers {
                    start: before,
                    end: before
                },
                "size {size}"
            );
        }
        // 1, 2.5 and 8 sizes of a 6 px pen.
        for (sizes, long) in [(1.0, 6.0), (2.5, 15.0), (8.0, 48.0)] {
            let t = Tapers::pen(6.0, length(sizes));
            assert_eq!(
                t,
                Tapers {
                    start: long,
                    end: long
                },
                "{sizes} sizes"
            );
            // On a stroke of 400 px: a point at both tips, narrower than the body up to the
            // length, the body from there on.
            let total = 400.0;
            assert_eq!(t.factor(0.0, total, true), 0.0);
            assert_eq!(t.factor(total, total, true), 0.0);
            assert_eq!(
                t.factor(long / 2.0, total, true),
                ease(0.5),
                "{sizes} sizes"
            );
            assert_eq!(t.factor(total - long / 2.0, total, true), ease(0.5));
            assert!(t.factor(long * 0.99, total, true) < 1.0);
            assert_eq!(t.factor(long, total, true), 1.0);
            assert_eq!(t.factor(total / 2.0, total, true), 1.0);
        }
        // A thin pen's shortest taper is still visible: the floor of 3 canvas pixels.
        assert_eq!(Tapers::pen(1.0, TaperLength::MIN).start, TAPER_MIN);
        assert_eq!(Tapers::pen(2.0, TaperLength::MAX).start, 16.0);
        // The longer the taper, the thinner a point at a given distance from the tip.
        for d in [1.0f32, 5.0, 20.0, 40.0] {
            let mut last = 0.0f32;
            for n in (2..=16).rev() {
                let t = Tapers::pen(6.0, length(n as f32 / 2.0));
                let f = t.factor(d, 400.0, true);
                assert!(f >= last, "{d} px from the tip, {} sizes", n as f32 / 2.0);
                last = f;
            }
        }
        // A short stroke keeps its body whatever the length: each end takes at most 30 %.
        let t = Tapers::pen(6.0, TaperLength::MAX);
        assert_eq!(t.lengths(60.0), (18.0, 18.0));
        assert_eq!(t.factor(30.0, 60.0, true), 1.0);
        let (start, end) = t.lengths(12.0);
        assert!((start - 3.6).abs() < 1e-5 && start == end);
        assert_eq!(t.factor(6.0, 12.0, true), 1.0);
        // The longer taper is the longer one in a union (the pencil's own lift-off stays).
        let lift = Tapers {
            start: 0.0,
            end: 15.0,
        };
        assert_eq!(lift.union(Tapers::pen(6.0, TaperLength::MIN)).end, 15.0);
        assert_eq!(lift.union(Tapers::pen(6.0, TaperLength::MAX)).end, 48.0);
        assert_eq!(lift.union(Tapers::pen(6.0, TaperLength::MAX)).start, 48.0);
    }

    #[test]
    fn a_settled_point_keeps_its_factor_at_every_length() {
        for sizes in [1.0, 2.5, 4.0, 8.0] {
            let t = Tapers::pen(6.0, TaperLength::from_sizes(sizes).unwrap());
            for total in [4.0f32, 12.0, 25.0, 60.0, 120.0, 170.0, 400.0] {
                let (start, end) = t.unsettled(total);
                for i in 0..=400 {
                    let d = i as f32;
                    if d > total || d < start || total - d < end {
                        continue;
                    }
                    let now = t.factor(d, total, true);
                    for more in [0.0f32, 1.0, 7.5, 40.0, 500.0] {
                        assert_eq!(
                            now,
                            t.factor(d, total + more, true),
                            "{sizes} sizes, {d} of {total} + {more}"
                        );
                    }
                }
            }
            // Monotone in the stroke's length: what is unsettled never shrinks back to
            // unsettled once settled at the start (`editor::least_lengths` relies on it).
            let mut settled_at_start = false;
            for total in 0..=600 {
                let (start, _) = t.unsettled(total as f32);
                if start == 0.0 {
                    settled_at_start = true;
                }
                assert!(
                    !settled_at_start || start == 0.0,
                    "{sizes} sizes, {total} px"
                );
            }
        }
    }

    #[test]
    fn a_settled_point_keeps_its_factor() {
        let t = Tapers::pen(6.0, TaperLength::DEFAULT);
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
