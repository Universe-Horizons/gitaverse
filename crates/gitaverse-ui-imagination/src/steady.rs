//! The averaging stabilizer: steadier lines that keep the shape the pen drew.
//!
//! A filter that only looks back trails the pen. Its lag cuts corners and shrinks small
//! writing, which is why the jitter filter of [`crate::feel::Smoother`] is held on a short
//! leash, and why a long pulled string erases a small letter. What that filter leaves on a
//! slowly drawn line is the hand's tremor: a few pixels long along the line, where the shapes
//! of letters are longer. The two can be told apart in space, by a filter that looks both ways
//! along the stroke, at the price of a short stretch behind the pen that is still settling.
//!
//! [`steady`] is the rule: a pure function of one stroke's *raw* points, which are what the
//! pen gave after the pressure curve, [`crate::feel::Smoother`] (the jitter filter, and above
//! a smoothing of 20 the pulled string) and the minimum point distance: what classic
//! smoothing stores. Every length is in view pixels (canvas pixels times the zoom), like the
//! other stabilizer lengths, and `s` is the arc length along the raw points.
//!
//! 1. **Anchors.** The stroke's two ends and every cusp. A cusp is a raw point where the chord
//!    arriving over [`CUSP_BASE`] of arc and the chord leaving over as much turn by at least
//!    60°; of a run of such points (within [`CUSP_RUN`] of its first) the sharpest counts. A
//!    point closer than half of [`CUSP_BASE`] to the start or the end is never a cusp.
//! 2. **The largest window.** A point's half-window is at most [`Averaging::window`] and never
//!    crosses an anchor: `min(window, s − s(anchor before), s(anchor after) − s)`. Under
//!    [`MIN_WINDOW`] the point is left as it is, so the anchors stay exactly in place.
//! 3. **Narrowed by the curve.** Up to [`NARROWINGS`] times: a quadratic is fitted to `x(s)`
//!    and `y(s)` over the half-window with the weights `(1 − u²)²`, the curvature `κ` at the
//!    point is taken from the fit, and the half-window becomes
//!    `min(largest, curve_share / κ)`, until it no longer shrinks by more than 3 %. The
//!    curvature is measured at the window's own scale: a small wobble averages out in a wide
//!    window and keeps it, a real loop converges on [`Averaging::curve_share`] times its
//!    radius and is left nearly untouched.
//! 4. **Gradual windows.** Along the stroke the half-window changes by at most one pixel per
//!    pixel of arc (a forward and a backward pass taking minima): neighbours with very
//!    different windows would leave a kink.
//! 5. **The position** is that fit over the final half-window, at the point, at most
//!    [`Averaging::limit`] from the raw position.
//! 6. **The pressure** is a weighted quadratic fit of the raw pressures over
//!    `min(pressure_window, s, total − s)`: only the two ends bound it, not the cusps. Tilt is
//!    left as the pen gave it.
//!
//! A stroke of fewer than [`MIN_POINTS`] points is left as it is.
//!
//! [`Steadier`] works the same rule out while a stroke is drawn. A point's steadied value
//! reads the raw points up to [`Averaging::unsettled`] of arc ahead of it and nothing beyond,
//! so once the stroke has grown that far past a point the point is *settled*: its value is
//! what the whole stroke will give, to the bit, and it is not worked out again. Nor is the
//! narrowing of a point's window (step 3) once the widest window it starts from ends before
//! the last raw point given: it read only raw points that stay, so of the points still
//! settling only those within [`Averaging::window`] of the pen are narrowed again at each
//! call. Feeding a stroke point by point therefore stores exactly the points that steadying
//! it at once stores. The arithmetic is `f64` in a fixed order with nothing but the four operations and
//! the square root, so the same points give the same bits everywhere.

#![expect(
    clippy::many_single_char_names,
    reason = "the fits and the path use the usual one-letter names of their maths"
)]

use std::collections::VecDeque;

use crate::feel::ONE_EURO_SHARE;
use crate::model::StrokePoint;

/// The half-window (view pixels) under which a point is left as it is.
pub const MIN_WINDOW: f32 = 1.0;
/// The arc (view pixels) each of the two chords of a cusp is taken over.
pub const CUSP_BASE: f32 = 2.0;
/// How far past its first point (view pixels of arc) a run of sharp turns counts as one cusp.
pub const CUSP_RUN: f32 = 2.0 * CUSP_BASE;
/// The most times a half-window is narrowed by the curvature measured in it.
pub const NARROWINGS: usize = 4;
/// The fewest points of a stroke that is steadied.
pub const MIN_POINTS: usize = 5;
/// The half-window of positions at the default smoothing (20) and above, view pixels.
pub const DEFAULT_WINDOW: f32 = 12.0;
/// The farthest a point moves at the default smoothing (20) and above, view pixels.
pub const DEFAULT_LIMIT: f32 = 1.2;
/// The half-window on a curve, as a share of the curve's radius.
pub const CURVE_SHARE: f32 = 0.7;
/// The widest half-window of pressures, view pixels.
pub const PRESSURE_WINDOW: f32 = 12.0;

/// The cosine of the least turn of a cusp (60°).
const CUSP_COS: f64 = 0.5;
/// A half-window stops narrowing when the curvature asks for at least this share of it.
const NARROWED: f64 = 0.97;
/// The fewest points a fit is made of.
const FIT_POINTS: usize = 4;
/// What every weight is raised by, so the points on a window's edge still count a little.
const EDGE_WEIGHT: f64 = 1e-6;
/// A fit whose points lie this close to one place along the arc (as a share of what they
/// weigh) has no curve to tell: the point is left as it is.
const DEGENERATE: f64 = 1e-12;
/// Kept between what can still change and what is settled, view pixels: far more than the
/// rounding of the arc lengths the two are told apart by.
const SLACK: f32 = 0.5;

/// The averaging stabilizer's lengths at one smoothing, view pixels. Every length is a
/// number at least 0 and the window at least [`MIN_WINDOW`] ([`Averaging::new`] refuses
/// anything else), so the rule can trust them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Averaging {
    window: f32,
    limit: f32,
    curve_share: f32,
    pressure_window: f32,
}

impl Averaging {
    /// Lengths of one's own: the widest half-window of positions (`window`), the farthest a
    /// point is moved (`limit`), the half-window on a curve as a share of its radius
    /// (`curve_share`) and the widest half-window of pressures (`pressure_window`). `None`
    /// unless each is a finite number, `window` at least [`MIN_WINDOW`] (a narrower one
    /// moves no point), `curve_share` above 0 and the other two at least 0.
    pub fn new(window: f32, limit: f32, curve_share: f32, pressure_window: f32) -> Option<Self> {
        let finite = [window, limit, curve_share, pressure_window]
            .iter()
            .all(|v| v.is_finite());
        (finite
            && window >= MIN_WINDOW
            && limit >= 0.0
            && curve_share > 0.0
            && pressure_window >= 0.0)
            .then_some(Self {
                window,
                limit,
                curve_share,
                pressure_window,
            })
    }

    /// The lengths at smoothing `amount` (0 to 1): up to [`ONE_EURO_SHARE`] (the default of
    /// 20) the window and the limit grow from nothing to [`DEFAULT_WINDOW`] and
    /// [`DEFAULT_LIMIT`] in a straight line, and above it they stay there (a higher smoothing
    /// adds the pulled string ahead of the averaging instead, [`crate::feel::Smoother`]). The
    /// pressure's window is the position's, at most [`PRESSURE_WINDOW`]. `None` where the
    /// window is under [`MIN_WINDOW`] (a smoothing of 0, or so little that no point could
    /// move): the points are then stored as the pen gave them.
    pub fn for_smoothing(amount: f32) -> Option<Self> {
        let amount = if amount.is_finite() {
            amount.clamp(0.0, 1.0)
        } else {
            ONE_EURO_SHARE
        };
        let share = (amount / ONE_EURO_SHARE).min(1.0);
        let window = DEFAULT_WINDOW * share;
        Self::new(
            window,
            DEFAULT_LIMIT * share,
            CURVE_SHARE,
            window.min(PRESSURE_WINDOW),
        )
    }

    /// The widest half-window a position is averaged over, along the stroke.
    pub fn window(&self) -> f32 {
        self.window
    }

    /// The farthest a point is moved from where the pen was.
    pub fn limit(&self) -> f32 {
        self.limit
    }

    /// The half-window on a curve, as a share of the curve's radius.
    pub fn curve_share(&self) -> f32 {
        self.curve_share
    }

    /// The widest half-window a pressure is averaged over, along the stroke.
    pub fn pressure_window(&self) -> f32 {
        self.pressure_window
    }

    /// How far behind the newest raw point (view pixels of arc along the raw points) a
    /// point's steadied value can still change as the stroke goes on. A point's own window
    /// reaches [`Self::window`] ahead; the gradual windows make it follow the windows of the
    /// points that far ahead, which reach as far again; and whether one of those windows ends
    /// at a cusp is known once the stroke is [`CUSP_RUN`] and [`CUSP_BASE`] past it (the run
    /// that cusp is the sharpest of, and the chord leaving the run's last point).
    pub fn unsettled(&self) -> f32 {
        2.0 * self.window + CUSP_RUN + CUSP_BASE + SLACK
    }
}

/// The points [`Steadier::steady`] worked out.
#[derive(Debug, Clone, PartialEq)]
pub struct Steadied {
    /// The first point worked out: the ones before it are settled and stay as they were.
    pub from: usize,
    /// The steadied points from there on, at the stored precision, each with the tilt of its
    /// raw point. A pending last point is left out: it is the stroke's end, which stays where
    /// it is.
    pub points: Vec<StrokePoint>,
}

/// The averaging stabilizer of one stroke while it is drawn (see the module notes).
#[derive(Debug, Clone)]
pub struct Steadier {
    rule: Averaging,
    /// View pixels per canvas pixel.
    zoom: f64,
    /// How far behind the newest raw point a point settles ([`Averaging::unsettled`]).
    unsettled: f64,
    /// The arc length at each raw point seen so far, view pixels.
    arc: Vec<f64>,
    /// The cusps found for good, by point.
    cusps: Vec<usize>,
    /// The first point whose part in a cusp is not decided for good.
    scan: usize,
    /// How many points are settled.
    settled: usize,
    /// The last settled point's half-window after the forward pass of the gradual windows.
    carry: f64,
    /// The narrowed half-windows known for good.
    narrowings: Narrowings,
}

/// A point's half-window narrowed from `largest` ([`Path::narrowed`]), kept because the
/// narrowing read only raw points that stay as they are: its widest window ended before the
/// last point given. The same point with the same largest half-window narrows the same way,
/// to the bit, however the stroke goes on, so a point still settling behind the pen is not
/// narrowed again at every sample (only those near the pen are: their largest half-window
/// ends at the stroke's end, which moves).
#[derive(Debug, Clone, Copy)]
struct Narrowing {
    largest: f64,
    half: f64,
    fit: Option<Fitted>,
}

/// The [`Narrowing`]s known, by point.
#[derive(Debug, Clone, Default)]
struct Narrowings {
    /// The point the first of `kept` is of: those before it are settled.
    from: usize,
    kept: VecDeque<Option<Narrowing>>,
}

impl Narrowings {
    /// Point `i`'s half-window narrowed from `largest` along `path`, as kept, or worked out
    /// (and kept when it read only points before the last stored one, `stored - 1`).
    fn narrowed(
        &mut self,
        path: &Path<'_>,
        i: usize,
        largest: f64,
        share: f64,
        stored: usize,
    ) -> (f64, Option<Fitted>) {
        let kept = i
            .checked_sub(self.from)
            .and_then(|k| self.kept.get(k).copied().flatten())
            .filter(|n| n.largest.to_bits() == largest.to_bits());
        if let Some(n) = kept {
            return (n.half, n.fit);
        }
        let (half, fit) = path.narrowed(i, largest, share);
        // The fits read the points up to the first one past `largest`: a stored one, which
        // the stroke keeps, so nothing that comes after it can enter the window.
        let lasting = stored
            .checked_sub(1)
            .is_some_and(|last| path.arc[last] - path.arc[i] > largest);
        if let Some(k) = i.checked_sub(self.from).filter(|_| lasting) {
            if self.kept.len() <= k {
                self.kept.resize(k + 1, None);
            }
            self.kept[k] = Some(Narrowing { largest, half, fit });
        }
        (half, fit)
    }

    /// Forgets the points before `settled`, which are not worked out again (unless nothing is
    /// settled any more, when they are narrowed again).
    fn settle(&mut self, settled: usize) {
        while self.from < settled {
            self.kept.pop_front();
            self.from += 1;
        }
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

impl Steadier {
    /// A stabilizer with the lengths `rule` for a stroke drawn at `zoom` (view pixels per
    /// canvas pixel).
    pub fn new(rule: Averaging, zoom: f32) -> Self {
        Self {
            rule,
            zoom: if zoom.is_finite() && zoom > 1e-3 {
                f64::from(zoom)
            } else {
                1.0
            },
            unsettled: f64::from(rule.unsettled()),
            arc: Vec::new(),
            cusps: Vec::new(),
            scan: 1,
            settled: 0,
            carry: 0.0,
            narrowings: Narrowings::default(),
        }
    }

    /// The farthest a steadied point lies from its raw point, canvas pixels (before the
    /// rounding to the stored precision).
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a few view pixels over a zoom of at least 0.001"
    )]
    pub fn limit(&self) -> f32 {
        (f64::from(self.rule.limit) / self.zoom) as f32
    }

    /// How many points are settled: [`Self::steady`] gives the points from there on.
    pub fn settled(&self) -> usize {
        self.settled
    }

    /// Nothing is settled any more: the next [`Self::steady`] works every point out again.
    /// For a raw pressure that changed at a settled point (the raw positions being what they
    /// were: see [`Self::restart`]).
    pub fn unsettle(&mut self) {
        self.settled = 0;
        self.carry = 0.0;
    }

    /// Forgets the stroke: the next [`Self::steady`] takes its points as a stroke it has not
    /// seen. For raw points that changed otherwise than by new ones coming after them (points
    /// taken away, or moved): what is kept between calls, the arc lengths, the cusps found
    /// for good and the narrowed half-windows, is of the points as they were.
    pub fn restart(&mut self) {
        self.arc.clear();
        self.cusps.clear();
        self.scan = 1;
        self.narrowings.clear();
        self.unsettle();
    }

    /// Steadies the stroke whose raw points so far are `points` (canvas pixels): the ones
    /// given before, unchanged in their positions, and any new ones after them (after any
    /// other change to them, [`Self::restart`] comes first). With `pending` the last of them
    /// is where the pen is now, not a point of the stroke yet (the next call may give another
    /// one, or none): the stroke is steadied as if it ended there.
    ///
    /// Returns the steadied points that are not settled. With `settle`, the points the stroke
    /// has grown [`Averaging::unsettled`] past are settled afterwards: they have their final
    /// values, and later calls leave them out.
    pub fn steady(&mut self, points: &[StrokePoint], pending: bool, settle: bool) -> Steadied {
        let stored = points.len() - usize::from(pending && !points.is_empty());
        if stored < self.arc.len() {
            // Fewer points than it was given before: not the same stroke.
            self.restart();
        }
        for k in self.arc.len()..points.len() {
            let s = match k.checked_sub(1) {
                Some(before) => self.arc[before] + self.gap(&points[before], &points[k]),
                None => 0.0,
            };
            self.arc.push(s);
        }
        let from = self.settled.min(stored);
        let steadied = self.work(points, stored, from, settle);
        // The pending point's arc goes with it.
        self.arc.truncate(stored);
        Steadied {
            from,
            points: steadied,
        }
    }

    /// The distance between two raw points, view pixels.
    fn gap(&self, a: &StrokePoint, b: &StrokePoint) -> f64 {
        let (dx, dy) = (
            f64::from(b.x) - f64::from(a.x),
            f64::from(b.y) - f64::from(a.y),
        );
        (dx * dx + dy * dy).sqrt() * self.zoom
    }

    /// The steadied points `from..stored` of `points` (whose arcs are in `self.arc`), and,
    /// with `settle`, what is settled afterwards.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::float_cmp,
        reason = "canvas pixels and pressures go back to the f32 they came in; a half-window \
                  is compared with itself, unchanged or not"
    )]
    fn work(
        &mut self,
        points: &[StrokePoint],
        stored: usize,
        from: usize,
        settle: bool,
    ) -> Vec<StrokePoint> {
        let n = points.len();
        if n < MIN_POINTS {
            return points[from..stored].iter().map(|p| p.quantized()).collect();
        }
        let cusps = self.find_cusps(points, stored, from);
        let path = Path {
            points,
            arc: &self.arc,
            zoom: self.zoom,
        };
        let rule = self.rule;
        let (window, min_window) = (f64::from(rule.window), f64::from(MIN_WINDOW));
        let total = path.arc[n - 1];

        // The half-windows: the largest the anchors allow, narrowed by the curve.
        let mut next_cusp = cusps.partition_point(|k| *k <= from);
        let mut narrowed = Vec::with_capacity(n - from);
        let mut fits = Vec::with_capacity(n - from);
        for i in from..n {
            while cusps.get(next_cusp).is_some_and(|k| *k <= i) {
                next_cusp += 1;
            }
            let before = next_cusp.checked_sub(1).map_or(0, |c| cusps[c]);
            let after = cusps.get(next_cusp).copied().unwrap_or(n - 1);
            let s = path.arc[i];
            let largest = window.min(s - path.arc[before]).min(path.arc[after] - s);
            let (half, fit) = if largest < min_window {
                (0.0, None)
            } else {
                self.narrowings
                    .narrowed(&path, i, largest, f64::from(rule.curve_share), stored)
            };
            narrowed.push(half);
            fits.push(fit);
        }

        // Gradual windows: at most a pixel of half-window per pixel of arc, both ways.
        let mut forward = narrowed.clone();
        let mut carried = (from > 0).then_some(self.carry);
        for (k, i) in (from..n).enumerate() {
            if let Some(before) = carried {
                forward[k] = forward[k].min(before + (path.arc[i] - path.arc[i - 1]));
            }
            carried = Some(forward[k]);
        }
        let mut halves = forward.clone();
        for k in (0..halves.len().saturating_sub(1)).rev() {
            let i = from + k;
            halves[k] = halves[k].min(halves[k + 1] + (path.arc[i + 1] - path.arc[i]));
        }

        let limit = f64::from(rule.limit);
        let pressure_window = f64::from(rule.pressure_window);
        let mut out = Vec::with_capacity(stored - from);
        for i in from..stored {
            let k = i - from;
            let raw = points[i];
            let half = halves[k];
            let moved = if half < min_window {
                None
            } else {
                match fits[k] {
                    // The fit the narrowing ended on was over this very half-window.
                    Some(fit) if half == narrowed[k] => fit,
                    _ => path.offset(i, half),
                }
            };
            let (mut x, mut y) = (f64::from(raw.x), f64::from(raw.y));
            if let Some((mut dx, mut dy)) = moved {
                let d = (dx * dx + dy * dy).sqrt();
                // `limit` is at least 0 (`Averaging::new`), so `d` is above 0 here.
                if d > limit {
                    (dx, dy) = (dx * limit / d, dy * limit / d);
                }
                x += dx / self.zoom;
                y += dy / self.zoom;
            }
            let s = path.arc[i];
            let reach = pressure_window.min(s).min(total - s);
            let pressure = if reach < min_window {
                None
            } else {
                path.fit(i, reach, |j| [f64::from(points[j].pressure)])
                    .map(|[p]| p[0].clamp(0.0, 1.0))
            };
            out.push(
                StrokePoint {
                    x: x as f32,
                    y: y as f32,
                    pressure: pressure.map_or(raw.pressure, |p| p as f32),
                    tilt: raw.tilt,
                }
                .quantized(),
            );
        }

        if settle && stored > 0 {
            let newest = self.arc[stored - 1];
            let was = self.settled;
            while self.settled < stored && self.arc[self.settled] + self.unsettled <= newest {
                self.settled += 1;
            }
            if self.settled > was {
                self.carry = forward[self.settled - 1 - from];
                self.narrowings.settle(self.settled);
            }
        }
        out
    }

    /// The cusps of `points` from the last one at or before point `from` on (ascending): those
    /// found for good before, those this look finds for good (kept for the next look), and
    /// those the stroke's end may still change.
    fn find_cusps(&mut self, points: &[StrokePoint], stored: usize, from: usize) -> Vec<usize> {
        let n = points.len();
        let path = Path {
            points,
            arc: &self.arc,
            zoom: self.zoom,
        };
        // What a decision at a point reads: the run it starts, and the chord leaving the
        // run's last point. Once the raw points that stay reach past that, it is final.
        let reads = f64::from(CUSP_RUN + CUSP_BASE + SLACK * 0.5);
        let newest = stored.checked_sub(1).map_or(0.0, |k| self.arc[k]);
        let run = f64::from(CUSP_RUN);
        // The turn at a point when it is sharp enough for a cusp (looked up twice where a
        // run ends on it).
        let mut known = None;
        let mut sharp = |i: usize| -> Option<f64> {
            match known {
                Some((k, cos)) if k == i => cos,
                _ => {
                    let cos = path.turn(i).filter(|cos| *cos <= CUSP_COS);
                    known = Some((i, cos));
                    cos
                }
            }
        };
        let mut found = Vec::new();
        let (mut scan, mut for_good) = (self.scan.max(1), true);
        let mut i = scan;
        while i + 1 < n {
            let decided = path.arc[i] + reads <= newest;
            let Some(first) = sharp(i) else {
                if for_good && decided {
                    scan = i + 1;
                } else {
                    for_good = false;
                }
                i += 1;
                continue;
            };
            // The sharpest of the run of sharp turns that starts here.
            let (mut last, mut sharpest, mut least) = (i, i, first);
            while last + 2 < n && path.arc[last + 1] - path.arc[i] <= run {
                let Some(cos) = sharp(last + 1) else {
                    break;
                };
                last += 1;
                if cos < least {
                    (sharpest, least) = (last, cos);
                }
            }
            if for_good && decided {
                self.cusps.push(sharpest);
                scan = last + 1;
            } else {
                for_good = false;
                found.push(sharpest);
            }
            i = last + 1;
        }
        self.scan = scan;
        // The windows of the points from `from` on end at these and at none before them.
        let first = self.cusps.partition_point(|k| *k <= from).saturating_sub(1);
        let mut cusps = self.cusps[first..].to_vec();
        cusps.append(&mut found);
        cusps
    }
}

/// The rule over one whole stroke: the steadied points of the raw `points` (canvas pixels)
/// drawn at `zoom` (view pixels per canvas pixel), at the stored precision.
pub fn steady(points: &[StrokePoint], zoom: f32, rule: Averaging) -> Vec<StrokePoint> {
    Steadier::new(rule, zoom)
        .steady(points, false, false)
        .points
}

/// A stroke's raw points with their arc lengths, in view pixels.
struct Path<'a> {
    points: &'a [StrokePoint],
    /// The arc length at each point.
    arc: &'a [f64],
    zoom: f64,
}

impl Path<'_> {
    fn xy(&self, j: usize) -> (f64, f64) {
        let p = &self.points[j];
        (f64::from(p.x) * self.zoom, f64::from(p.y) * self.zoom)
    }

    /// The polyline's point at arc length `target` (clamped to the stroke), looked for from
    /// point `near`.
    fn at(&self, near: usize, target: f64) -> (f64, f64) {
        let n = self.points.len();
        // Not `clamp`, which panics on a bound that is not a number (a point at no number
        // makes every arc length after it one): `max` and `min` pass over it.
        let target = target.max(0.0).min(self.arc[n - 1]);
        // The first point at or past the target.
        let mut j = near;
        if self.arc[j] >= target {
            while j > 0 && self.arc[j - 1] >= target {
                j -= 1;
            }
        } else {
            while j + 1 < n && self.arc[j] < target {
                j += 1;
            }
        }
        if j == 0 {
            return self.xy(0);
        }
        let t = (target - self.arc[j - 1]) / (self.arc[j] - self.arc[j - 1]).max(1e-9);
        let (a, b) = (self.xy(j - 1), self.xy(j));
        (a.0 * (1.0 - t) + b.0 * t, a.1 * (1.0 - t) + b.1 * t)
    }

    /// The cosine of the turn at point `i`, from the chord arriving over [`CUSP_BASE`] of arc
    /// to the chord leaving over as much. `None` closer than half of that to either end of
    /// the stroke, and where a chord has no length.
    fn turn(&self, i: usize) -> Option<f64> {
        let base = f64::from(CUSP_BASE);
        let (s, total) = (self.arc[i], self.arc[self.points.len() - 1]);
        if s < base * 0.5 || total - s < base * 0.5 {
            return None;
        }
        let p = self.xy(i);
        let (from, to) = (self.at(i, s - base), self.at(i, s + base));
        let (a, b) = ((p.0 - from.0, p.1 - from.1), (to.0 - p.0, to.1 - p.1));
        let la = (a.0 * a.0 + a.1 * a.1).sqrt();
        let lb = (b.0 * b.0 + b.1 * b.1).sqrt();
        if la < 1e-6 || lb < 1e-6 {
            return None;
        }
        Some((a.0 * b.0 + a.1 * b.1) / (la * lb))
    }

    /// A quadratic fitted to what `value` gives for the points within `half` of point `i`
    /// along the arc, weighted by `(1 − u²)²` (`u` the distance as a share of `half`): for
    /// each value its fit at the point, its slope there and half its second derivative.
    /// `None` with fewer than [`FIT_POINTS`] points.
    fn fit<const K: usize>(
        &self,
        i: usize,
        half: f64,
        value: impl Fn(usize) -> [f64; K],
    ) -> Option<[[f64; 3]; K]> {
        let s = self.arc[i];
        let (mut lo, mut hi) = (i, i);
        while lo > 0 && s - self.arc[lo - 1] <= half {
            lo -= 1;
        }
        while hi + 1 < self.arc.len() && self.arc[hi + 1] - s <= half {
            hi += 1;
        }
        if hi - lo + 1 < FIT_POINTS {
            return None;
        }
        // The moments of the weights and of the values, with the arc as a share of the
        // half-window (so the three unknowns are of one size).
        let mut m = [0.0f64; 5];
        let mut b = [[0.0f64; 3]; K];
        for j in lo..=hi {
            let u = (self.arc[j] - s) / half;
            let q = 1.0 - u * u;
            let w = q * q + EDGE_WEIGHT;
            let (wu, wuu) = (w * u, w * u * u);
            m[0] += w;
            m[1] += wu;
            m[2] += wuu;
            m[3] += wuu * u;
            m[4] += wuu * u * u;
            for (sum, v) in b.iter_mut().zip(value(j)) {
                sum[0] += w * v;
                sum[1] += wu * v;
                sum[2] += wuu * v;
            }
        }
        // The normal equations, by their LDLᵀ factors.
        let (l1, l2) = (m[1] / m[0], m[2] / m[0]);
        let d1 = m[2] - l1 * m[1];
        let e = m[3] - l1 * m[2];
        let l21 = e / d1;
        let d2 = m[4] - l2 * m[2] - l21 * e;
        let least = m[0] * DEGENERATE;
        if !(m[0] > 0.0 && d1 > least && d2 > least) {
            return None;
        }
        Some(b.map(|b| {
            let y1 = b[1] - l1 * b[0];
            let y2 = b[2] - l2 * b[0] - l21 * y1;
            let c2 = y2 / d2;
            let c1 = y1 / d1 - l21 * c2;
            let c0 = b[0] / m[0] - l1 * c1 - l2 * c2;
            [c0, c1 / half, c2 / (half * half)]
        }))
    }

    /// The fit of the position around point `i` over `half`, as offsets from the point.
    fn place(&self, i: usize, half: f64) -> Option<[[f64; 3]; 2]> {
        let at = self.xy(i);
        self.fit(i, half, |j| {
            let p = self.xy(j);
            [p.0 - at.0, p.1 - at.1]
        })
    }

    /// Where the fit over `half` puts point `i`, from where it is.
    fn offset(&self, i: usize, half: f64) -> Option<(f64, f64)> {
        self.place(i, half).map(|[x, y]| (x[0], y[0]))
    }

    /// Point `i`'s half-window, narrowed from `largest` by the curvature measured in it, and,
    /// when the last fit was over the half-window returned, the offset it gave (`None` in it
    /// for too few points to fit).
    fn narrowed(&self, i: usize, largest: f64, share: f64) -> (f64, Option<Fitted>) {
        let mut half = largest;
        for _ in 0..NARROWINGS {
            let Some([x, y]) = self.place(i, half) else {
                return (half, Some(None));
            };
            let speed = (x[1] * x[1] + y[1] * y[1]).sqrt();
            let curvature =
                (x[1] * 2.0 * y[2] - y[1] * 2.0 * x[2]).abs() / (speed * speed * speed).max(1e-9);
            let wanted = if curvature > 1e-9 {
                largest.min(share / curvature)
            } else {
                largest
            };
            if wanted >= half * NARROWED {
                return (half, Some(Some((x[0], y[0]))));
            }
            half = wanted.max(f64::from(MIN_WINDOW) * 0.5);
        }
        (half, None)
    }
}

/// Where a fit puts its point, from where it is (view pixels); `None` for too few points.
type Fitted = Option<(f64, f64)>;

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    reason = "test data"
)]
mod tests {
    use super::*;

    fn rule() -> Averaging {
        Averaging::for_smoothing(ONE_EURO_SHARE).unwrap()
    }

    /// The stroke through `xy` at pressure 0.6, at the stored precision.
    fn stroke(xy: impl IntoIterator<Item = (f64, f64)>) -> Vec<StrokePoint> {
        xy.into_iter()
            .map(|(x, y)| StrokePoint::new(x as f32, y as f32, 0.6).quantized())
            .collect()
    }

    /// A deterministic source of numbers from 0 to 1 (xorshift).
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }

        /// A standard normal number.
        fn gauss(&mut self) -> f64 {
            let (a, b) = (self.next().max(1e-12), self.next());
            (-2.0 * a.ln()).sqrt() * (std::f64::consts::TAU * b).cos()
        }
    }

    fn off(a: &StrokePoint, b: &StrokePoint) -> f64 {
        (f64::from(a.x) - f64::from(b.x)).hypot(f64::from(a.y) - f64::from(b.y))
    }

    #[test]
    fn the_lengths_follow_the_smoothing() {
        // The default: the lengths the rule was tuned with on real strokes.
        let default = rule();
        assert_eq!(
            (
                default.window(),
                default.limit(),
                default.curve_share(),
                default.pressure_window()
            ),
            (12.0, 1.2, 0.7, 12.0)
        );
        // Below it both shrink to nothing; the pressure's window is the position's.
        let half = Averaging::for_smoothing(0.1).unwrap();
        assert_eq!(
            (half.window(), half.limit(), half.pressure_window()),
            (6.0, 0.6, 6.0)
        );
        let mut last = 0.0;
        for i in 2..=20u8 {
            let rule = Averaging::for_smoothing(f32::from(i) / 100.0).unwrap();
            assert!(rule.window() > last && rule.curve_share() == CURVE_SHARE);
            last = rule.window();
        }
        // Above it they stay the default's: a higher smoothing adds the pulled string ahead
        // of the averaging instead (`feel::Smoother`), so the part still settling behind the
        // pen is as long at 100 as at 20.
        for i in 20..=100u8 {
            assert_eq!(
                Averaging::for_smoothing(f32::from(i) / 100.0),
                Some(default),
                "{i}"
            );
        }
        // No smoothing, or too little for any point to move: the pen's points as they are.
        assert_eq!(Averaging::for_smoothing(0.0), None);
        assert_eq!(Averaging::for_smoothing(0.01), None);
        assert_eq!(Averaging::for_smoothing(-3.0), None);
        assert!(Averaging::for_smoothing(0.02).is_some());
        // Past the slider's end is its end; not a number is the default.
        assert_eq!(Averaging::for_smoothing(7.0), Some(default));
        assert_eq!(Averaging::for_smoothing(f32::NAN), Some(default));
        // A point settles two windows, a cusp's run and a cusp's chord behind the pen.
        assert_eq!(default.unsettled(), 30.5);
        assert_eq!(half.unsettled(), 18.5);
    }

    #[test]
    fn lengths_of_ones_own_are_checked() {
        // What the rule is given is what it can work with: a number, at least 0, a window
        // wide enough to move a point and a curve share above 0.
        let ok = Averaging::new(12.0, 1.2, 0.7, 12.0);
        assert_eq!(ok, Some(rule()));
        assert!(Averaging::new(MIN_WINDOW, 0.0, 0.1, 0.0).is_some());
        for (window, limit, share, pressure) in [
            (f32::NAN, 1.2, 0.7, 12.0),
            (12.0, f32::NAN, 0.7, 12.0),
            (12.0, 1.2, f32::NAN, 12.0),
            (12.0, 1.2, 0.7, f32::NAN),
            (f32::INFINITY, 1.2, 0.7, 12.0),
            (12.0, f32::INFINITY, 0.7, 12.0),
            (0.5, 1.2, 0.7, 12.0),
            (-12.0, 1.2, 0.7, 12.0),
            (12.0, -1.2, 0.7, 12.0),
            (12.0, 1.2, 0.0, 12.0),
            (12.0, 1.2, -0.7, 12.0),
            (12.0, 1.2, 0.7, -12.0),
        ] {
            assert_eq!(
                Averaging::new(window, limit, share, pressure),
                None,
                "{window} {limit} {share} {pressure}"
            );
        }
        // A limit of 0 holds every point where the pen put it, and a pressure window under a
        // pixel leaves the pressures as they came: nothing a caller builds stores a point
        // that is no number.
        let mut rng = Rng(0x0bad_cafe);
        let raw = wandering(&mut rng, 120, 0.6, 0.3);
        let held = Averaging::new(12.0, 0.0, 0.7, 0.5).unwrap();
        assert_eq!(steady(&raw, 1.0, held), raw);
    }

    #[test]
    fn a_stroke_of_a_few_points_is_left_as_it_is() {
        let few = stroke([(10.0, 10.0), (10.4, 10.9), (11.3, 10.2), (12.0, 11.0)]);
        assert_eq!(steady(&few, 1.0, rule()), few);
        assert_eq!(steady(&[], 1.0, rule()), []);
        assert_eq!(steady(&few[..1], 1.0, rule()), few[..1]);
        // The same shallow zigzag over nine points is steadied: its middle moves toward its
        // line, and its ends stay.
        let nine = stroke((0..9).map(|i| {
            let y = if i % 2 == 0 { 10.0 } else { 10.3 };
            (10.0 + 0.75 * f64::from(i), y)
        }));
        let steadied = steady(&nine, 1.0, rule());
        assert_eq!((steadied[0], steadied[8]), (nine[0], nine[8]));
        assert!(
            steadied[4].y > nine[4].y + 0.05,
            "{:?} from {:?}",
            steadied[4],
            nine[4]
        );
    }

    /// A circle and a half of radius `r` view pixels around (200, 200) canvas pixels, a point
    /// every 0.6 view pixels.
    fn circle(r: f64, zoom: f64) -> Vec<StrokePoint> {
        let n = ((std::f64::consts::TAU * r * 1.5 / 0.6) as usize).max(8);
        stroke((0..n).map(|i| {
            let a = std::f64::consts::TAU * 1.5 * i as f64 / (n - 1) as f64;
            (200.0 + r / zoom * a.cos(), 200.0 + r / zoom * a.sin())
        }))
    }

    /// The mean distance from (200, 200) of the middle half of `points`, canvas pixels.
    fn radius(points: &[StrokePoint]) -> f64 {
        let middle = &points[points.len() / 4..3 * points.len() / 4];
        middle
            .iter()
            .map(|p| (f64::from(p.x) - 200.0).hypot(f64::from(p.y) - 200.0))
            .sum::<f64>()
            / middle.len() as f64
    }

    #[test]
    fn circles_keep_their_radius() {
        // From a loop of a small letter to a wide arc, at three zooms, at the default and at
        // the strongest smoothing (the same lengths): the curve narrows the window, so no
        // circle is pulled inwards (a plain average over 12 px would shrink a 5 px loop to
        // nothing).
        for (zoom, amount) in [(1.0, 0.2), (2.0, 0.2), (0.5, 0.2), (1.0, 1.0)] {
            let rule = Averaging::for_smoothing(amount).unwrap();
            for r in [2.0, 3.0, 5.0, 8.0, 12.0, 20.0, 40.0] {
                let raw = circle(r, zoom);
                let steadied = steady(&raw, zoom as f32, rule);
                let change = radius(&steadied) / radius(&raw) - 1.0;
                assert!(
                    change.abs() < 0.005,
                    "zoom {zoom}, smoothing {amount}: a radius of {r} px changes by {change}"
                );
            }
        }
    }

    /// How far the points of a line along y = 100 lie off it, rms, leaving out both ends.
    fn off_the_line(points: &[StrokePoint]) -> f64 {
        let inner = &points[30..points.len() - 30];
        (inner
            .iter()
            .map(|p| (f64::from(p.y) - 100.0).powi(2))
            .sum::<f64>()
            / inner.len() as f64)
            .sqrt()
    }

    #[test]
    fn a_jittery_line_gets_steadier() {
        // A straight line, a point every 0.6 px, each one 0.15 px off (as much again along
        // the line): three quarters of the jitter go.
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let noisy = stroke((0..400).map(|i| {
            (
                20.0 + 0.6 * f64::from(i) + 0.15 * rng.gauss(),
                100.0 + 0.15 * rng.gauss(),
            )
        }));
        let steadied = steady(&noisy, 1.0, rule());
        let (before, after) = (off_the_line(&noisy), off_the_line(&steadied));
        assert!((0.12..0.18).contains(&before), "{before}");
        assert!(after < 0.35 * before, "{before} px became {after} px");
        // A hand's tremor on a slow line, waves 5 to 9 px long and a third of a pixel high,
        // is taken out almost whole.
        let wave =
            |x: f64, length: f64, phase: f64| (std::f64::consts::TAU * x / length + phase).sin();
        let trembling = stroke((0..400).map(|i| {
            let x = 0.6 * f64::from(i);
            let tremor = wave(x, 5.0, 0.0) + 0.7 * wave(x, 7.3, 1.0) + 0.5 * wave(x, 9.1, 2.0);
            (20.0 + x, 100.0 + 0.2 * tremor)
        }));
        let steadied = steady(&trembling, 1.0, rule());
        let (before, after) = (off_the_line(&trembling), off_the_line(&steadied));
        assert!((0.15..0.22).contains(&before), "{before}");
        assert!(after < 0.1 * before, "{before} px became {after} px");
        // With less smoothing less of it goes, with none nothing.
        let light = off_the_line(&steady(
            &trembling,
            1.0,
            Averaging::for_smoothing(0.1).unwrap(),
        ));
        assert!(after < light && light < before, "{after} {light} {before}");
    }

    /// The share of a wobble of half a pixel and `wavelength` view pixels on a straight line
    /// that is left after steadying.
    fn wobble_passed(wavelength: f64, zoom: f64, rule: Averaging) -> f64 {
        let n = 500;
        let raw = stroke((0..n).map(|i| {
            let x = 300.0 * f64::from(i) / f64::from(n - 1);
            let y = 100.0 + 0.5 * (std::f64::consts::TAU * x / wavelength).sin();
            (x / zoom, y / zoom)
        }));
        let steadied = steady(&raw, zoom as f32, rule);
        steadied[60..steadied.len() - 60]
            .iter()
            .map(|p| (f64::from(p.y) * zoom - 100.0).abs())
            .fold(0.0, f64::max)
            / 0.5
    }

    #[test]
    fn a_wobble_goes_and_a_wave_stays_by_their_length_along_the_line() {
        // What the prototype measured at the default: 0 %, 2 %, 7 %, 31 %, 83 % and 99 %.
        for (wavelength, least, most) in [
            (3.0, 0.0, 0.03),
            (5.0, 0.0, 0.06),
            (8.0, 0.02, 0.12),
            (12.0, 0.22, 0.40),
            (20.0, 0.75, 0.90),
            (40.0, 0.95, 1.02),
        ] {
            for zoom in [1.0, 2.0, 0.5] {
                let passed = wobble_passed(wavelength, zoom, rule());
                assert!(
                    (least..=most).contains(&passed),
                    "{wavelength} px at zoom {zoom}: {passed} passes"
                );
            }
        }
        // The strongest smoothing averages as the default does: what it takes out on top
        // is the pulled string's (`feel::Smoother`), ahead of the averaging.
        let strong = Averaging::for_smoothing(1.0).unwrap();
        assert_eq!(strong, rule());
        assert_eq!(
            wobble_passed(20.0, 1.0, strong),
            wobble_passed(20.0, 1.0, rule())
        );
    }

    /// A zigzag of `legs` straight legs of 15 px that turn back by 120°, a point every
    /// 0.5 px, with a little noise on every point but the corners and the ends.
    fn zigzag(legs: usize, rng: &mut Rng) -> (Vec<StrokePoint>, Vec<usize>) {
        let (per_leg, mut xy, mut corners) = (30, Vec::new(), Vec::new());
        for leg in 0..legs {
            let up = leg % 2 == 0;
            for i in 0..per_leg {
                let t = f64::from(i) / f64::from(per_leg);
                let x = 50.0 + 7.5 * (leg as f64 + t);
                let y = if up {
                    100.0 - 13.0 * t
                } else {
                    87.0 + 13.0 * t
                };
                let corner = i == 0;
                if corner && leg > 0 {
                    corners.push(xy.len());
                }
                let noise = if corner { 0.0 } else { 0.12 };
                xy.push((x + noise * rng.gauss(), y + noise * rng.gauss()));
            }
        }
        (stroke(xy), corners)
    }

    #[test]
    fn cusps_and_both_ends_stay_exactly_in_place() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let (raw, corners) = zigzag(6, &mut rng);
        assert_eq!(corners.len(), 5);
        for (zoom, amount) in [(1.0, 0.2), (1.84, 0.2), (1.0, 0.6), (1.0, 1.0)] {
            let steadied = steady(&raw, zoom, Averaging::for_smoothing(amount).unwrap());
            assert_eq!(steadied.len(), raw.len());
            assert_eq!(steadied[0], raw[0]);
            assert_eq!(steadied.last(), raw.last());
            for corner in &corners {
                assert_eq!(
                    steadied[*corner], raw[*corner],
                    "zoom {zoom}, smoothing {amount}: corner {corner}"
                );
            }
            // The legs between them are steadied.
            let moved = raw.iter().zip(&steadied).filter(|(a, b)| a != b).count();
            assert!(moved > raw.len() / 2, "{moved} of {} moved", raw.len());
        }
    }

    /// A stroke that wanders, turns sharply now and then and trembles, a point every
    /// `step` canvas pixels or so, with a pressure that drifts.
    fn wandering(rng: &mut Rng, n: usize, step: f64, tremor: f64) -> Vec<StrokePoint> {
        let mut out: Vec<StrokePoint> = Vec::with_capacity(n);
        let (mut x, mut y) = (300.0, 300.0);
        let (mut heading, mut turning, mut pressure) = (rng.next() * 6.0, 0.0, 0.5);
        for i in 0..n {
            let point = StrokePoint {
                x: x as f32,
                y: y as f32,
                pressure: pressure as f32,
                tilt: (i % 3 == 0).then_some((0.25, -0.5)),
            }
            .quantized();
            // As the editor stores them: no two points on one spot.
            if out.last().is_none_or(|last| off(last, &point) >= 0.05) {
                out.push(point);
            }
            let stride = step * (0.4 + 1.6 * rng.next());
            turning = 0.9 * turning + 0.06 * rng.gauss();
            heading += turning * stride * 0.3;
            if rng.next() < 0.03 {
                // A cusp, or a hairpin over the next points.
                heading += std::f64::consts::PI * (0.5 + 0.5 * rng.next());
            }
            x += heading.cos() * stride + tremor * rng.gauss();
            y += heading.sin() * stride + tremor * rng.gauss();
            pressure = (pressure + 0.03 * rng.gauss()).clamp(0.02, 1.0);
        }
        out
    }

    #[test]
    fn no_point_moves_further_than_the_limit() {
        let mut rng = Rng(0x0dd_ba11_5eed);
        // Half a diagonal of the grid the stored points are rounded to.
        let rounding = 0.005 * std::f64::consts::SQRT_2 + 1e-6;
        for (zoom, amount, tremor) in [
            (1.0, 0.2, 0.6),
            (1.84, 0.2, 0.6),
            (0.5, 0.2, 1.5),
            (1.0, 0.05, 0.6),
            (1.0, 0.6, 1.2),
            (1.0, 1.0, 1.0),
        ] {
            let rule = Averaging::for_smoothing(amount).unwrap();
            let limit = f64::from(rule.limit()) / f64::from(zoom);
            assert!(
                (f64::from(Steadier::new(rule, zoom).limit()) - limit).abs() < 1e-6,
                "the limit in canvas pixels"
            );
            // A tenth of the limit as well: the rule seldom asks for a move as long as its
            // limit, and then the limit is what holds every point.
            let tight = Averaging::new(
                rule.window(),
                rule.limit() * 0.1,
                rule.curve_share(),
                rule.pressure_window(),
            )
            .unwrap();
            let (mut moved_most, mut held) = (0.0f64, 0);
            for _ in 0..6 {
                let raw = wandering(
                    &mut rng,
                    300,
                    0.8 / f64::from(zoom),
                    tremor / f64::from(zoom),
                );
                for (a, b) in raw.iter().zip(&steady(&raw, zoom, rule)) {
                    let moved = off(a, b);
                    assert!(
                        moved <= limit + rounding,
                        "zoom {zoom}, smoothing {amount}: {a:?} moved {moved} px to {b:?}"
                    );
                    moved_most = moved_most.max(moved);
                }
                for (a, b) in raw.iter().zip(&steady(&raw, zoom, tight)) {
                    let moved = off(a, b);
                    assert!(
                        moved <= 0.1 * limit + rounding,
                        "zoom {zoom}, smoothing {amount}: {a:?} moved {moved} px to {b:?}"
                    );
                    held += usize::from(moved > 0.1 * limit - rounding);
                }
            }
            // The strokes are rough enough to be steadied, and for the tight limit to hold.
            assert!(
                moved_most * f64::from(zoom) > 0.25 && held > 10,
                "zoom {zoom}, smoothing {amount}: {moved_most} px at most, {held} held"
            );
        }
    }

    #[test]
    fn pressure_loses_its_shiver_and_keeps_what_the_hand_meant() {
        // A line 80 px long, a point every 0.5 px: the pressure rises from 0.3 to 0.8 and
        // shivers by ±0.03 from point to point.
        let n: u16 = 161;
        let raw: Vec<StrokePoint> = (0..n)
            .map(|i| {
                let t = f32::from(i) / f32::from(n - 1);
                let shiver = if i % 2 == 0 { 0.03 } else { -0.03 };
                StrokePoint {
                    x: 20.0 + 80.0 * t,
                    y: 50.0,
                    pressure: 0.3 + 0.5 * t + shiver,
                    tilt: Some((0.5 * t, -0.25)),
                }
                .quantized()
            })
            .collect();
        let steadied = steady(&raw, 1.0, rule());
        // Both ends keep the pressure the pen had there.
        assert_eq!(steadied[0].pressure, raw[0].pressure);
        assert_eq!(steadied[160].pressure, raw[160].pressure);
        for (i, (a, b)) in raw.iter().zip(&steadied).enumerate() {
            // The positions of a straight line stay, and the tilt is the pen's.
            assert_eq!((a.x, a.y, a.tilt), (b.x, b.y, b.tilt), "point {i}");
            // More than a window from the ends the shiver is gone and the rise is there.
            if (24..137).contains(&i) {
                let meant = 0.3 + 0.5 * i as f32 / 160.0;
                assert!(
                    (b.pressure - meant).abs() < 0.004,
                    "point {i}: {} for {meant}",
                    b.pressure
                );
            }
        }
        // A press the hand meant, 20 px long, keeps its height: only what is shorter than
        // the window is evened out.
        let pressed: Vec<StrokePoint> = (0..n)
            .map(|i| {
                let x = 20.0 + 0.5 * f32::from(i);
                let bump = (-((x - 60.0) / 10.0).powi(2)).exp();
                StrokePoint::new(x, 50.0, 0.4 + 0.4 * bump).quantized()
            })
            .collect();
        let steadied = steady(&pressed, 1.0, rule());
        let top = |points: &[StrokePoint]| points.iter().map(|p| p.pressure).fold(0.0, f32::max);
        assert!((top(&pressed) - 0.8).abs() < 1e-3);
        assert!(top(&steadied) > 0.77, "{}", top(&steadied));
        // The fit never leaves the pen's range.
        let hard: Vec<StrokePoint> = (0..n)
            .map(|i| {
                let p = if (40..120).contains(&i) { 1.0 } else { 0.0 };
                StrokePoint::new(20.0 + 0.5 * f32::from(i), 50.0, p)
            })
            .collect();
        let steadied = steady(&hard, 1.0, rule());
        assert!(steadied.iter().all(|p| (0.0..=1.0).contains(&p.pressure)));
        assert!(steadied[80].pressure == 1.0 && steadied[10].pressure == 0.0);
    }

    /// `points` fed as the editor feeds them: after every point or two the stroke is steadied
    /// as if it ended at the pen (a point of its own, most of the time), and what is settled
    /// is kept as it was given then. When the pen lifts the last point is the end.
    fn fed(points: &[StrokePoint], steadier: &mut Steadier, rng: &mut Rng) -> Vec<StrokePoint> {
        let mut out: Vec<StrokePoint> = Vec::new();
        let mut k = 0;
        while k < points.len() {
            k = (k + 1 + usize::from(rng.next() < 0.2)).min(points.len());
            let mut so_far = points[..k].to_vec();
            let pending = rng.next() < 0.8;
            if pending {
                let last = so_far[k - 1];
                so_far.push(
                    StrokePoint::new(
                        last.x + 0.06 + 1.2 * rng.next() as f32,
                        last.y + 1.1 * (rng.next() as f32 - 0.5),
                        rng.next() as f32,
                    )
                    .quantized(),
                );
            }
            let steadied = steadier.steady(&so_far, pending, k > 3);
            assert!(steadied.from <= steadier.settled() && steadier.settled() < k.max(1));
            assert_eq!(steadied.from + steadied.points.len(), k);
            out.truncate(steadied.from);
            out.extend(steadied.points);
        }
        let steadied = steadier.steady(points, false, false);
        out.truncate(steadied.from);
        out.extend(steadied.points);
        out
    }

    #[test]
    fn fed_point_by_point_it_stores_what_the_whole_stroke_gives() {
        let mut rng = Rng(0x1234_5678_9abc_def1);
        let mut settled = 0;
        for (zoom, amount, step) in [
            (1.0, 0.2, 0.5),
            (1.84, 0.2, 0.4),
            (0.5, 0.2, 2.5),
            (1.0, 0.05, 0.5),
            (1.0, 0.6, 1.0),
            (2.5, 1.0, 0.8),
        ] {
            let rule = Averaging::for_smoothing(amount).unwrap();
            for round in 0..5 {
                let tremor = if round % 2 == 0 { 0.3 } else { 0.08 };
                let raw = wandering(&mut rng, 180, step, tremor * step);
                let whole = steady(&raw, zoom, rule);
                let mut steadier = Steadier::new(rule, zoom);
                let piecewise = fed(&raw, &mut steadier, &mut rng);
                settled += steadier.settled();
                assert!(
                    whole == piecewise,
                    "zoom {zoom}, smoothing {amount}, stroke {round}: point {:?} differs",
                    whole.iter().zip(&piecewise).position(|(a, b)| a != b)
                );
            }
        }
        // The strokes were long enough for most of their points to settle on the way.
        assert!(settled > 2000, "{settled}");
    }

    #[test]
    fn a_kept_narrowing_is_what_the_whole_stroke_narrows_to() {
        // A slow line at the default smoothing (the widest windows), grown a point at a time
        // with the pen a little ahead each time, as the editor feeds it: every half-window
        // kept between calls is, to the bit, the one the whole stroke narrows that point to.
        let mut rng = Rng(0x0dd_ba11_5eed);
        let rule = rule();
        let raw = wandering(&mut rng, 600, 0.45, 0.12);
        let mut whole = Steadier::new(rule, 1.0);
        whole.steady(&raw, false, false);
        let path = Path {
            points: &raw,
            arc: &whole.arc,
            zoom: 1.0,
        };
        let share = f64::from(rule.curve_share());
        let mut steadier = Steadier::new(rule, 1.0);
        let mut checked = 0;
        for k in 1..raw.len() {
            let mut so_far = raw[..k].to_vec();
            let pen = raw[k];
            so_far.push(StrokePoint::new(pen.x + 0.3, pen.y - 0.2, pen.pressure).quantized());
            steadier.steady(&so_far, true, true);
            let kept = &steadier.narrowings;
            for (j, n) in kept.kept.iter().enumerate() {
                let Some(n) = n else { continue };
                let (half, fit) = path.narrowed(kept.from + j, n.largest, share);
                assert!(
                    half.to_bits() == n.half.to_bits() && fit == n.fit,
                    "point {} after {k} points",
                    kept.from + j
                );
                checked += 1;
            }
        }
        // Most of the part still settling was kept rather than narrowed again.
        assert!(checked > 20_000, "{checked}");
    }

    #[test]
    fn a_point_settles_no_sooner_than_the_cusp_rule_can_reach_it() {
        // Thirteen points of a small hook, at a smoothing of 5 (a window of 3 px). Points 6
        // to 9 turn sharply, one run of sharp turns. While the stroke has twelve points the
        // sharpest of them is point 6, a cusp: the chord leaving point 9 is cut short by the
        // stroke's end. With the thirteenth point that chord has its length, point 9 turns
        // more than point 6 and is the cusp: the windows of points 4 and 5 no longer end at
        // point 6, and point 3's window, which follows theirs, grows.
        let raw = stroke([
            (300.19, 307.51),
            (299.75, 308.45),
            (299.58, 309.4),
            (299.43, 309.84),
            (299.24, 310.81),
            (299.21, 311.97),
            (299.63, 312.86),
            (300.79, 313.09),
            (301.59, 312.73),
            (302.32, 311.67),
            (302.15, 311.02),
            (301.52, 310.41),
            (301.11, 310.31),
        ]);
        let rule = Averaging::for_smoothing(0.05).unwrap();
        assert_eq!((rule.window(), rule.unsettled()), (3.0, 12.5));
        let whole = steady(&raw, 1.0, rule);
        let feed = |mut steadier: Steadier| {
            let mut out: Vec<StrokePoint> = Vec::new();
            for k in 1..=raw.len() {
                let steadied = steadier.steady(&raw[..k], false, true);
                out.truncate(steadied.from);
                out.extend(steadied.points);
            }
            (out, steadier.settled())
        };
        // Settled two windows and a cusp's chord behind the pen (8 px), point 3 would be
        // settled by the twelfth point, 8.03 px ahead of it, and keep what that stroke gave.
        let sooner = Steadier {
            unsettled: f64::from(2.0 * rule.window() + CUSP_BASE),
            ..Steadier::new(rule, 1.0)
        };
        let (hasty, settled) = feed(sooner);
        assert!(settled > 3);
        assert_ne!(hasty[3], whole[3]);
        assert_eq!((hasty[3].x, whole[3].x), (299.45, 299.44));
        // At the distance the rule reads, the stroke fed point by point is the whole one.
        let (patient, _) = feed(Steadier::new(rule, 1.0));
        assert_eq!(patient, whole);
    }

    #[test]
    fn a_changed_pressure_is_followed_once_nothing_is_settled() {
        let mut rng = Rng(0x5eed_1e55);
        let mut raw = wandering(&mut rng, 160, 0.6, 0.1);
        let mut steadier = Steadier::new(rule(), 1.0);
        let mut stored: Vec<StrokePoint> = Vec::new();
        for k in 1..=raw.len() {
            let steadied = steadier.steady(&raw[..k], false, true);
            stored.truncate(steadied.from);
            stored.extend(steadied.points);
        }
        assert!(steadier.settled() > 20, "{}", steadier.settled());
        assert_eq!(stored, steady(&raw, 1.0, rule()));
        // The first points get another pressure (the pen's first contact, known late).
        for point in &mut raw[..6] {
            point.pressure = 0.9;
        }
        steadier.unsettle();
        assert_eq!(steadier.settled(), 0);
        let steadied = steadier.steady(&raw, false, true);
        assert_eq!(steadied.from, 0);
        assert_eq!(steadied.points, steady(&raw, 1.0, rule()));
        assert_eq!(steadied.points[0].pressure, 0.9);
        assert_ne!(steadied.points[3], stored[3]);
        // Another stroke (fewer points than before) starts over.
        let other = wandering(&mut rng, 40, 0.6, 0.1);
        let steadied = steadier.steady(&other, false, true);
        assert_eq!(steadied.from, 0);
        assert_eq!(steadied.points, steady(&other, 1.0, rule()));
    }

    #[test]
    fn a_stroke_whose_points_were_taken_away_is_started_over() {
        // A stroke loses its first two points while two new ones come at its end: as many
        // points as before, but not the points the arc lengths and the cusps were kept for.
        let mut rng = Rng(0xc0ff_ee00_1234);
        let raw = wandering(&mut rng, 120, 0.6, 0.2);
        let (before, after) = (&raw[..100], &raw[2..102]);
        let whole = steady(after, 1.0, rule());
        let mut steadier = Steadier::new(rule(), 1.0);
        let first = steadier.steady(before, false, true);
        assert_eq!(first.points.len(), 100 - first.from);
        assert!(steadier.settled() > 10, "{}", steadier.settled());
        // Told so, it works the stroke out as one it has not seen.
        steadier.restart();
        assert_eq!(steadier.settled(), 0);
        let steadied = steadier.steady(after, false, true);
        assert_eq!(steadied.from, 0);
        assert_eq!(steadied.points, whole);
        // Not told, it would have kept the arc lengths of the points that are gone.
        let mut stale = Steadier::new(rule(), 1.0);
        stale.steady(before, false, false);
        assert_ne!(stale.steady(after, false, false).points, whole);
    }

    #[test]
    fn a_point_at_no_number_or_at_infinity_does_not_stop_the_rule() {
        // The editor never stores one, but the rule is public: a coordinate that is not a
        // number, or infinite, makes the arc lengths after it no numbers. The rule then leaves
        // the points it cannot measure as they are and steadies the others, without a panic.
        let mut rng = Rng(0xbad_5eed);
        let clean = wandering(&mut rng, 60, 0.6, 0.2);
        for odd in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for at in [0, 3, 30, 58, 59] {
                let mut raw = clean.clone();
                raw[at].x = odd;
                let steadied = steady(&raw, 1.0, rule());
                assert_eq!(steadied.len(), raw.len(), "{odd} at {at}");
                for (k, (a, b)) in raw.iter().zip(&steadied).enumerate() {
                    if a.x.is_finite() {
                        assert!(
                            b.x.is_finite() && b.y.is_finite() && b.pressure.is_finite(),
                            "{odd} at {at}: point {k} became {b:?}"
                        );
                    }
                }
                // Fed point by point, it gives a value to every point without a panic too.
                let mut steadier = Steadier::new(rule(), 1.0);
                for k in 1..=raw.len() {
                    let fed = steadier.steady(&raw[..k], false, true);
                    assert_eq!(fed.from + fed.points.len(), k);
                }
            }
            // Every point at it.
            let all: Vec<StrokePoint> =
                clean.iter().map(|p| StrokePoint { x: odd, ..*p }).collect();
            assert_eq!(steady(&all, 1.0, rule()).len(), all.len());
        }
    }

    #[test]
    fn the_rule_measures_in_view_pixels() {
        // The same hand movement on the screen, drawn at 100 % and at 250 %: the steadied
        // strokes are the same on the screen (to the rounding of the stored canvas pixels).
        let mut rng = Rng(0xfeed_f00d);
        let at_1 = wandering(&mut rng, 200, 0.7, 0.25);
        let zoom = 2.5f32;
        let at_zoom: Vec<StrokePoint> = at_1
            .iter()
            .map(|p| StrokePoint {
                x: p.x / zoom,
                y: p.y / zoom,
                ..*p
            })
            .collect();
        let (a, b) = (steady(&at_1, 1.0, rule()), steady(&at_zoom, zoom, rule()));
        let mut moved = 0.0f64;
        for ((p, q), raw) in a.iter().zip(&b).zip(&at_1) {
            let on_screen = StrokePoint::new(q.x * zoom, q.y * zoom, q.pressure);
            assert!(off(p, &on_screen) < 0.03, "{p:?} and {on_screen:?}");
            assert!((p.pressure - q.pressure).abs() <= 0.001);
            moved = moved.max(off(p, raw));
        }
        assert!(moved > 0.3, "{moved}");
        // A zoom that is no number counts as 100 %.
        assert_eq!(steady(&at_1, f32::NAN, rule()), a);
        assert_eq!(steady(&at_1, 0.0, rule()), a);
    }
}
