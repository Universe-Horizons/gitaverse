//! The scorecard's measures: plain functions of a stroke's stored points.
//!
//! Everything is computed in `f64` on the decimals `drawing.json` holds ([`decimal`]), so the
//! values do not carry the `f32` model's representation error (up to 0.00006 px at x = 1000,
//! enough to move a point across one of the thresholds below). The widths and tones are the
//! crate's own brush laws ([`BrushParams::radius`] and [`BrushParams::tone`]).
//!
//! | Measure | Definition |
//! |---|---|
//! | Body | the points whose arc length lies strictly between 15 % and 85 % of the stroke's length, in strokes of more than 20 points ([`Track::body`]) |
//! | Percentiles | linear between the two nearest ranks, numpy's default ([`percentile`]) |
//! | Width | twice the brush law's radius at the stored pressure, before taper and tilt |
//! | Ridge tone | the brush law's tone at the stored pressure, before the stroke opacity (the pencil's darkness on a paper ridge) |
//! | Turning | the path resampled every 1 px of arc length (linear); *absolute* is the sum of the turns' sizes, *net* the size of their sum, both in degrees per 100 px of the resampled path; *tremor* is absolute − net: the turning that goes back and forth ([`turning`]) |
//! | Width shiver | the width less the width smoothed along the arc by a Gaussian of sigma 4 px (for the ink pen's law, linear in the pressure, that is 0.85 × size × the same difference of the pressure), at the points more than 8 px from both ends of ink strokes of more than 40 points and 20 px; its standard deviation and its largest size ([`shiver`]) |
//! | Backward hook | the editor's rule (`hooks`, the design's `hooks_rule.py`), at 100 %: within 6 px of the start, the point farthest back along the heading the stroke settles into (the chord between the first points at 6 and 12 px) lies more than 0.3 px behind the first point, no point before it presses harder than it by more than 0.02, and it is at most 10 points in (50 ms at the sheet's 5 ms a point); the end is the mirror image, judged on what the start leaves; strokes of at least 4 points and 12 px are judged, whatever the brush's size ([`hook`]) |
//! | Shape | how far a replayed stroke's stored points lie from the input's path and the input's points from the stored path, the ratio of their bounding boxes and how far each end moved ([`StrokeShape`]) |
//! | Hand | the pressures of the strokes' bodies, counted as the app counts those of a session's strokes for "Fit to my hand" ([`hand`]); the pressure curve fitted to them is the crate's `PressureCurve::fitted` |

#![expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "ranks and counts of at most a few thousand points"
)]

use std::f64::consts::{PI, TAU};

use gitaverse_ui_imagination::feel::HandPressures;
use gitaverse_ui_imagination::law::BrushParams;
use gitaverse_ui_imagination::model::{BrushKind, COORD_DECIMALS, Stroke, UNIT_DECIMALS};

/// The share of a stroke's length left out of its body at each end.
pub(crate) const BODY_MARGIN: f64 = 0.15;
/// A stroke needs more points than this for its body to be measured.
pub(crate) const BODY_MIN_POINTS: usize = 20;
/// The arc length between the points the turning is measured on, canvas pixels.
pub(crate) const TURNING_STEP: f64 = 1.0;
/// The sigma of the Gaussian the width shiver is measured against, canvas pixels of arc.
pub(crate) const SHIVER_SIGMA: f64 = 4.0;
/// An ink stroke needs more points than this for its shiver to be measured.
pub(crate) const SHIVER_MIN_POINTS: usize = 40;
/// An ink stroke must be longer than this for its shiver to be measured, canvas pixels.
pub(crate) const SHIVER_MIN_LENGTH: f64 = 20.0;
/// How far from a tip a hook may reach, and over which the heading after (before) it is taken,
/// canvas pixels: the editor's `hooks::REACH`, view pixels, at 100 %.
pub(crate) const HOOK_REACH: f64 = 6.0;
/// How far behind (ahead of) its own tip a stroke must go to have a hook, canvas pixels.
pub(crate) const HOOK_MIN_BACK: f64 = 0.3;
/// How much harder than the start hook's last point (the end hook's first) a point of the hook
/// may press: more, and the tip was drawn.
pub(crate) const HOOK_PRESSURE_RISE: f64 = 0.02;
/// The most points a hook has: the editor's 50 ms (`hooks::MAX_TIME`) at the sheet's 5 ms a
/// point (stored points have no times).
pub(crate) const HOOK_MOST_POINTS: usize = 10;
/// A stroke needs this many points for its tips to be judged.
pub(crate) const HOOK_MIN_POINTS: usize = 4;
/// A bounding box side shorter than this (canvas pixels) has no ratio: a stroke that is 2 px
/// wide and a third of a pixel off would read as a shape that grew by a sixth.
pub(crate) const MIN_EXTENT: f64 = 8.0;

/// The number `drawing.json` holds for `v`: `v` rounded to `decimals` places, as the `f64`
/// nearest to that decimal (what a reader that parses the file as `f64` sees). Every stroke the
/// editor stores or the format reads is on that grid (`model::quantize`).
pub(crate) fn decimal(v: f32, decimals: u32) -> f64 {
    let scale = 10f64.powi(i32::try_from(decimals).unwrap_or(0));
    (f64::from(v) * scale).round() / scale
}

/// One stroke as the measures read it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Track {
    /// The brush.
    pub(crate) brush: BrushKind,
    /// The diameter at full pressure, canvas pixels.
    pub(crate) size: f64,
    /// The stored positions, canvas pixels.
    pub(crate) at: Vec<[f64; 2]>,
    /// The stored pressures (after the pressure curve).
    pub(crate) pressure: Vec<f64>,
    /// The width the brush law draws at each point, canvas pixels.
    pub(crate) width: Vec<f64>,
    /// The tone the brush law draws at each point.
    pub(crate) tone: Vec<f64>,
    /// The length of the path from the first point to each point, canvas pixels.
    pub(crate) arc: Vec<f64>,
}

impl Track {
    /// The track of `stroke`.
    pub(crate) fn of(stroke: &Stroke) -> Self {
        let law = BrushParams::of(stroke);
        let at: Vec<[f64; 2]> = stroke
            .points
            .iter()
            .map(|p| [decimal(p.x, COORD_DECIMALS), decimal(p.y, COORD_DECIMALS)])
            .collect();
        let mut arc = Vec::with_capacity(at.len());
        let mut length = 0.0;
        for (i, p) in at.iter().enumerate() {
            if let Some(before) = i.checked_sub(1).and_then(|k| at.get(k)) {
                length += distance(*before, *p);
            }
            arc.push(length);
        }
        Self {
            brush: stroke.brush,
            size: decimal(stroke.size, COORD_DECIMALS),
            pressure: stroke
                .points
                .iter()
                .map(|p| decimal(p.pressure, UNIT_DECIMALS))
                .collect(),
            width: stroke
                .points
                .iter()
                .map(|p| 2.0 * f64::from(law.radius(p.pressure)))
                .collect(),
            tone: stroke
                .points
                .iter()
                .map(|p| f64::from(law.tone(p.pressure)))
                .collect(),
            at,
            arc,
        }
    }

    /// The number of points.
    pub(crate) fn len(&self) -> usize {
        self.at.len()
    }

    /// The length of the path, canvas pixels.
    pub(crate) fn length(&self) -> f64 {
        self.arc.last().copied().unwrap_or(0.0)
    }

    /// The indices of the body's points (none for a stroke of [`BODY_MIN_POINTS`] points or
    /// fewer).
    pub(crate) fn body(&self) -> impl Iterator<Item = usize> + '_ {
        let total = self.length();
        let (from, to) = (BODY_MARGIN * total, (1.0 - BODY_MARGIN) * total);
        let counts = self.len() > BODY_MIN_POINTS;
        self.arc
            .iter()
            .enumerate()
            .filter(move |(_, s)| counts && **s > from && **s < to)
            .map(|(i, _)| i)
    }

    /// The width and the height of the points' bounding box, canvas pixels.
    pub(crate) fn extent(&self) -> (f64, f64) {
        let side = |axis: usize| {
            let (lo, hi) = self
                .at
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                    (lo.min(p[axis]), hi.max(p[axis]))
                });
            (hi - lo).max(0.0)
        };
        (side(0), side(1))
    }
}

/// How the hand that drew `tracks` presses: the stored pressures of every stroke's body
/// ([`Track::body`]), counted as the app counts the pen pressures of a session's strokes. They
/// are the pen's own pressures when the strokes were drawn with the linear curve, as the
/// recorded sheet's were (a stroke stores its pressures after the curve, and, drawn with the
/// averaging stabilizer, steadied along the stroke).
///
/// As in the app, a stroke of the eraser is left out: a hand presses differently to rub
/// something out than to draw. (A drawing does not say which strokes the pen's eraser end
/// drew, or which were cancelled, as the app knows of a session's.)
///
/// The app takes a stroke's body by its pen samples, which come at an even rate; stored points
/// have no times, so here it is the body by length, as every other measure of the scorecard.
pub(crate) fn hand(tracks: &[Track]) -> HandPressures {
    let mut hand = HandPressures::new();
    for track in tracks.iter().filter(|t| t.brush != BrushKind::Eraser) {
        for i in track.body() {
            hand.add(track.pressure[i] as f32);
        }
    }
    hand
}

/// The distance between two points.
fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

/// The `q`-th percentile (0 to 100) of `sorted` (ascending): linear between the two nearest
/// ranks, as numpy's default. `NaN` for no values.
pub(crate) fn percentile(sorted: &[f64], q: f64) -> f64 {
    let Some(last) = sorted.len().checked_sub(1) else {
        return f64::NAN;
    };
    let rank = q / 100.0 * last as f64;
    let below = (rank.floor() as usize).min(last);
    let above = (below + 1).min(last);
    sorted[below] + (rank - below as f64) * (sorted[above] - sorted[below])
}

/// The percentiles of one quantity over a set of points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Band {
    /// The 10th percentile.
    pub(crate) p10: f64,
    /// The 25th percentile.
    pub(crate) p25: f64,
    /// The median.
    pub(crate) median: f64,
    /// The 75th percentile.
    pub(crate) p75: f64,
    /// The 90th percentile.
    pub(crate) p90: f64,
    /// The 99th percentile.
    pub(crate) p99: f64,
    /// How many points.
    pub(crate) n: usize,
}

impl Band {
    /// The band of `values`, `None` when there are none.
    pub(crate) fn of(mut values: Vec<f64>) -> Option<Self> {
        if values.is_empty() {
            return None;
        }
        values.sort_by(f64::total_cmp);
        Some(Self {
            p10: percentile(&values, 10.0),
            p25: percentile(&values, 25.0),
            median: percentile(&values, 50.0),
            p75: percentile(&values, 75.0),
            p90: percentile(&values, 90.0),
            p99: percentile(&values, 99.0),
            n: values.len(),
        })
    }

    /// The 90th percentile over the 10th: how much thicker the heavy passages are.
    pub(crate) fn ratio(&self) -> f64 {
        self.p90 / self.p10
    }

    /// The 90th percentile less the 10th.
    pub(crate) fn range(&self) -> f64 {
        self.p90 - self.p10
    }
}

/// A path's turning, degrees per 100 px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Turning {
    /// The sum of the sizes of the turns.
    pub(crate) absolute: f64,
    /// The size of the sum of the turns: what the shape itself turns.
    pub(crate) net: f64,
}

impl Turning {
    /// The turning that goes back and forth: a slow line's tremor.
    pub(crate) fn tremor(&self) -> f64 {
        self.absolute - self.net
    }
}

/// The turning of `track`, `None` when it is shorter than three resampled points.
pub(crate) fn turning(track: &Track) -> Option<Turning> {
    let total = track.length();
    let count = track.len();
    if count < 2 {
        return None;
    }
    // The path every `TURNING_STEP` of arc length from its start (never its end point).
    let mut resampled: Vec<[f64; 2]> = Vec::new();
    let mut segment = 0;
    loop {
        let arc = resampled.len() as f64 * TURNING_STEP;
        if arc >= total {
            break;
        }
        while segment + 2 < count && track.arc[segment + 1] <= arc {
            segment += 1;
        }
        let (from, to) = (track.at[segment], track.at[segment + 1]);
        let span = track.arc[segment + 1] - track.arc[segment];
        let along = arc - track.arc[segment];
        resampled.push(if span > 0.0 {
            [
                (to[0] - from[0]) / span * along + from[0],
                (to[1] - from[1]) / span * along + from[1],
            ]
        } else {
            from
        });
    }
    let mut length = 0.0;
    let headings: Vec<f64> = resampled
        .windows(2)
        .map(|w| {
            let (dx, dy) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
            length += dx.hypot(dy);
            dy.atan2(dx)
        })
        .collect();
    if headings.len() < 2 || length <= 0.0 {
        return None;
    }
    let (mut absolute, mut net) = (0.0, 0.0);
    for w in headings.windows(2) {
        // The turn from one step to the next, in -180° to 180°.
        let turn = (w[1] - w[0] + PI).rem_euclid(TAU) - PI;
        absolute += turn.abs();
        net += turn;
    }
    Some(Turning {
        absolute: absolute.to_degrees() / length * 100.0,
        net: net.abs().to_degrees() / length * 100.0,
    })
}

/// `values` smoothed along the arc lengths `arc` by a Gaussian of sigma `sigma`.
fn gauss_along(values: &[f64], arc: &[f64], sigma: f64) -> Vec<f64> {
    arc.iter()
        .map(|at| {
            let (mut sum, mut weight) = (0.0, 0.0);
            for (v, s) in values.iter().zip(arc) {
                let w = (-0.5 * ((s - at) / sigma).powi(2)).exp();
                sum += w * v;
                weight += w;
            }
            sum / weight
        })
        .collect()
}

/// The width shiver of `track` at each point it is measured at (see the module's table), canvas
/// pixels: none for another brush than the ink pen and for a stroke too short.
pub(crate) fn shiver(track: &Track) -> Vec<f64> {
    let total = track.length();
    if track.brush != BrushKind::Ink
        || track.len() <= SHIVER_MIN_POINTS
        || total <= SHIVER_MIN_LENGTH
    {
        return Vec::new();
    }
    let smooth = gauss_along(&track.width, &track.arc, SHIVER_SIGMA);
    let margin = 2.0 * SHIVER_SIGMA;
    track
        .arc
        .iter()
        .zip(track.width.iter().zip(&smooth))
        .filter(|(s, _)| **s > margin && **s < total - margin)
        .map(|(_, (width, smooth))| width - smooth)
        .collect()
}

/// The width shiver over a set of points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Shiver {
    /// The standard deviation, canvas pixels.
    pub(crate) rms: f64,
    /// The largest size, canvas pixels.
    pub(crate) max: f64,
    /// How many points.
    pub(crate) n: usize,
}

impl Shiver {
    /// The shiver of `values` ([`shiver`] of every stroke), `None` when there are none.
    pub(crate) fn of(values: &[f64]) -> Option<Self> {
        if values.is_empty() {
            return None;
        }
        let n = values.len() as f64;
        let mean = values.iter().sum::<f64>() / n;
        let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
        Some(Self {
            rms: variance.sqrt(),
            max: values.iter().fold(0.0, |m, v| m.max(v.abs())),
            n: values.len(),
        })
    }
}

/// The backward hooks of one stroke: how many points and how much path (of the whole stroke) are
/// a hook at each tip, the end judged on what the start leaves. All zero without a hook.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Hook {
    /// The points before the start's farthest point back.
    pub(crate) start_points: usize,
    /// The path before it, canvas pixels.
    pub(crate) start_px: f64,
    /// The points after the end's farthest point forward.
    pub(crate) end_points: usize,
    /// The path after it, canvas pixels.
    pub(crate) end_px: f64,
}

/// The arc length at each of `at`, from the first.
fn arcs(at: &[[f64; 2]]) -> Vec<f64> {
    let mut arc = Vec::with_capacity(at.len());
    let mut length = 0.0;
    for (i, p) in at.iter().enumerate() {
        if let Some(before) = i.checked_sub(1).and_then(|k| at.get(k)) {
            length += distance(*before, *p);
        }
        arc.push(length);
    }
    arc
}

/// The unit direction of the chord between the first points at arc lengths `from` and `to` or
/// beyond (the first no further than the point before the last, the second after the first),
/// `None` when they coincide.
fn heading(at: &[[f64; 2]], arc: &[f64], from: f64, to: f64) -> Option<[f64; 2]> {
    let last = at.len().checked_sub(1)?;
    let first_at = |s: f64| arc.partition_point(|a| *a < s);
    let near = first_at(from).min(last.checked_sub(1)?);
    let far = first_at(to).min(last).max(near + 1);
    let (start, end) = (at[near], at[far]);
    let length = distance(start, end);
    (length > 1e-9).then(|| [(end[0] - start[0]) / length, (end[1] - start[1]) / length])
}

/// How far `p` lies from `from` along the unit direction `h`.
fn along(p: [f64; 2], from: [f64; 2], h: [f64; 2]) -> f64 {
    (p[0] - from[0]) * h[0] + (p[1] - from[1]) * h[1]
}

/// How many first points of `at` (with their `pressure`s) are a start hook.
fn start_hook(at: &[[f64; 2]], pressure: &[f64]) -> usize {
    let arc = arcs(at);
    let n = at.len();
    if n < HOOK_MIN_POINTS || arc[n - 1] < 2.0 * HOOK_REACH {
        return 0;
    }
    let Some(h) = heading(at, &arc, HOOK_REACH, 2.0 * HOOK_REACH) else {
        return 0;
    };
    // The first point farthest back along the heading the stroke settles into.
    let (mut back, mut b) = (0.0, 0);
    for (i, (s, p)) in arc.iter().zip(at).enumerate() {
        if *s > HOOK_REACH {
            break;
        }
        let along = along(*p, at[0], h);
        if along < back {
            (back, b) = (along, i);
        }
    }
    let pressed = pressure[b] + HOOK_PRESSURE_RISE;
    if b == 0
        || back >= -HOOK_MIN_BACK
        || pressure[..b].iter().any(|p| *p > pressed)
        || b > HOOK_MOST_POINTS
    {
        return 0;
    }
    b
}

/// How many last points of `at` (with their `pressure`s) are an end hook.
fn end_hook(at: &[[f64; 2]], pressure: &[f64]) -> usize {
    let arc = arcs(at);
    let n = at.len();
    if n < HOOK_MIN_POINTS || arc[n - 1] < 2.0 * HOOK_REACH {
        return 0;
    }
    let total = arc[n - 1];
    let Some(h) = heading(at, &arc, total - 2.0 * HOOK_REACH, total - HOOK_REACH) else {
        return 0;
    };
    // The first point farthest forward along the heading the stroke arrives with.
    let (mut ahead, mut f) = (f64::NEG_INFINITY, n - 1);
    for (i, (s, p)) in arc.iter().zip(at).enumerate() {
        if total - *s > HOOK_REACH {
            continue;
        }
        let along = along(*p, at[n - 1], h);
        if along > ahead {
            (ahead, f) = (along, i);
        }
    }
    let pressed = pressure[f] + HOOK_PRESSURE_RISE;
    if f == n - 1
        || ahead <= HOOK_MIN_BACK
        || pressure[f + 1..].iter().any(|p| *p > pressed)
        || n - 1 - f > HOOK_MOST_POINTS
    {
        return 0;
    }
    n - 1 - f
}

/// The backward hooks of `track`, `None` when it is too short to judge (under
/// [`HOOK_MIN_POINTS`] points or twice [`HOOK_REACH`] long).
pub(crate) fn hook(track: &Track) -> Option<Hook> {
    let n = track.len();
    let total = track.length();
    if n < HOOK_MIN_POINTS || total < 2.0 * HOOK_REACH {
        return None;
    }
    let start = start_hook(&track.at, &track.pressure);
    let end = end_hook(&track.at[start..], &track.pressure[start..]);
    Some(Hook {
        start_points: start,
        start_px: track.arc[start],
        end_points: end,
        end_px: total - track.arc[n - 1 - end],
    })
}

/// How far a set of points lies from a path.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Offsets {
    /// The largest distance, canvas pixels.
    pub(crate) max: f64,
    /// The sum of the squared distances.
    pub(crate) sum_sq: f64,
    /// How many points.
    pub(crate) n: usize,
}

impl Offsets {
    /// The distances of `points` from the polyline through `path`.
    fn of(points: &[[f64; 2]], path: &[[f64; 2]]) -> Self {
        let mut out = Self::default();
        for p in points {
            let d = off_path(*p, path);
            out.max = out.max.max(d);
            out.sum_sq += d * d;
            out.n += 1;
        }
        out
    }

    /// The root mean square distance, canvas pixels (0 for no points).
    pub(crate) fn rms(&self) -> f64 {
        if self.n == 0 {
            0.0
        } else {
            (self.sum_sq / self.n as f64).sqrt()
        }
    }

    /// Both sets of points taken together.
    pub(crate) fn with(self, other: Self) -> Self {
        Self {
            max: self.max.max(other.max),
            sum_sq: self.sum_sq + other.sum_sq,
            n: self.n + other.n,
        }
    }
}

/// The distance from `p` to the polyline through `path` (to its one point when it has one,
/// infinite when it has none).
pub(crate) fn off_path(p: [f64; 2], path: &[[f64; 2]]) -> f64 {
    if let [only] = path {
        return distance(p, *only);
    }
    let mut best = f64::INFINITY;
    for w in path.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        best = best.min((p[0] - a[0] - dx * t).hypot(p[1] - a[1] - dy * t));
    }
    best
}

/// The shape of one replayed stroke against its input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct StrokeShape {
    /// The input's points.
    pub(crate) input_points: usize,
    /// The stored points.
    pub(crate) stored_points: usize,
    /// The stored points' distances from the input's path.
    pub(crate) stored_off_input: Offsets,
    /// The input's points' distances from the stored path.
    pub(crate) input_off_stored: Offsets,
    /// The stored bounding box's width over the input's (`None` under [`MIN_EXTENT`]).
    pub(crate) width_ratio: Option<f64>,
    /// The stored bounding box's height over the input's (`None` under [`MIN_EXTENT`]).
    pub(crate) height_ratio: Option<f64>,
    /// How far the first stored point is from the input's first, canvas pixels.
    pub(crate) start_moved: f64,
    /// How far the last stored point is from the input's last, canvas pixels.
    pub(crate) end_moved: f64,
}

impl StrokeShape {
    /// The shape of `stored` against `input`.
    pub(crate) fn of(input: &Track, stored: &Track) -> Self {
        let ((iw, ih), (sw, sh)) = (input.extent(), stored.extent());
        let ratio = |stored: f64, input: f64| (input >= MIN_EXTENT).then(|| stored / input);
        let moved = |a: Option<&[f64; 2]>, b: Option<&[f64; 2]>| match (a, b) {
            (Some(a), Some(b)) => distance(*a, *b),
            _ => 0.0,
        };
        Self {
            input_points: input.len(),
            stored_points: stored.len(),
            stored_off_input: Offsets::of(&stored.at, &input.at),
            input_off_stored: Offsets::of(&input.at, &stored.at),
            width_ratio: ratio(sw, iw),
            height_ratio: ratio(sh, ih),
            start_moved: moved(input.at.first(), stored.at.first()),
            end_moved: moved(input.at.last(), stored.at.last()),
        }
    }
}
