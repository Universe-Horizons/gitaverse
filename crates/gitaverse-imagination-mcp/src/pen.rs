//! Pen samples: what the server feeds the editor, and the timing it gives input that came
//! without timestamps.
//!
//! The editor's stabilizer (a one-euro filter) and its minimum point distance work on time and
//! speed, so a stroke needs plausible timing to look like a hand drew it. Input without `t_ms`
//! is walked like a pen: samples at the tablet's rate ([`PEN_RATE_HZ`]) along the path, at a
//! cruising speed that eases in after the touch-down and out before the lift, and slows down
//! in tight turns (the two-thirds power law of hand movement: speed falls with the cube root of
//! the curvature). The pen looks ahead by at least one step for turns, and a sample always
//! lands on each corner of the given path, so fast strokes keep their corners.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::many_single_char_names,
    reason = "sample counts and canvas coordinates are small; f32 is the editor's precision"
)]

/// The tablet rate the generated timing follows, samples per second.
pub const PEN_RATE_HZ: f32 = 200.0;
/// The pen's cruising speed when the caller gives none, canvas pixels per second.
pub const DEFAULT_SPEED: f32 = 600.0;
/// The slowest cruising speed accepted, canvas pixels per second.
pub const MIN_SPEED: f32 = 20.0;
/// The fastest cruising speed accepted, canvas pixels per second.
pub const MAX_SPEED: f32 = 5000.0;
/// The most samples one stroke may have (given or generated).
pub const MAX_SAMPLES: usize = 100_000;
/// The farthest a point may be from the canvas origin on either axis, canvas pixels (the
/// largest canvas is 8192 a side; far-off points only cost time and break the saved file).
pub const MAX_COORD: f32 = 20_000.0;
/// The longest a timed stroke may last, milliseconds (ten minutes).
pub const MAX_STROKE_MS: f64 = 600_000.0;

/// The shortest arc length over which the heading change is measured, canvas pixels (each
/// side); it grows to one cruising step, so a fast pen sees a turn before it passes it.
const CURVE_WINDOW: f32 = 4.0;
/// The turn at a given point (radians) from which it counts as a corner that a sample must
/// land on.
const CORNER_TURN: f32 = 0.17;
/// How close an existing sample must be to a corner to stand for it, canvas pixels.
const CORNER_SNAP: f32 = 0.3;
/// The curvature (1 / radius, per canvas pixel) up to which the pen keeps its cruising speed.
const CRUISE_CURVATURE: f32 = 1.0 / 60.0;
/// The slowest share of the cruising speed in the tightest turn.
const MIN_TURN_SHARE: f32 = 0.12;
/// The distance over which the pen accelerates after the touch-down (and slows before the
/// lift), canvas pixels.
const EASE_DISTANCE: f32 = 30.0;
/// The share of the cruising speed at the touch-down and at the lift.
const EASE_START: f32 = 0.35;

/// One pen sample as the caller gave it (canvas pixels, pressure 0 to 1, tilt -1 to 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PenPoint {
    /// Horizontal position, canvas pixels from the left edge.
    pub x: f32,
    /// Vertical position, canvas pixels from the top edge.
    pub y: f32,
    /// Pen pressure, 0 to 1.
    pub pressure: f32,
    /// Milliseconds since the stroke's first sample, when given.
    pub t_ms: Option<f64>,
    /// Pen tilt, each axis -1 to 1, when given.
    pub tilt: Option<(f32, f32)>,
}

impl PenPoint {
    /// A point without timing or tilt.
    pub const fn new(x: f32, y: f32, pressure: f32) -> Self {
        Self {
            x,
            y,
            pressure,
            t_ms: None,
            tilt: None,
        }
    }
}

/// A pen sample with its time, ready for the editor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimedSample {
    /// Horizontal position, canvas pixels.
    pub x: f32,
    /// Vertical position, canvas pixels.
    pub y: f32,
    /// Pen pressure, 0 to 1.
    pub pressure: f32,
    /// Milliseconds since the stroke's first sample.
    pub t_ms: f64,
    /// Pen tilt, each axis -1 to 1.
    pub tilt: Option<(f32, f32)>,
}

/// The samples of `points` with their own timing (every point must have `t_ms`).
pub fn timed_as_given(points: &[PenPoint]) -> Vec<TimedSample> {
    points
        .iter()
        .map(|p| TimedSample {
            x: p.x,
            y: p.y,
            pressure: p.pressure,
            t_ms: p.t_ms.unwrap_or(0.0),
            tilt: p.tilt,
        })
        .collect()
}

/// The polyline through `points` with its cumulative arc lengths.
struct Path<'a> {
    points: &'a [PenPoint],
    arc: Vec<f32>,
    /// The arc lengths of the interior points where the path turns by [`CORNER_TURN`] or more.
    corners: Vec<f32>,
}

impl<'a> Path<'a> {
    fn new(points: &'a [PenPoint]) -> Self {
        let mut arc = Vec::with_capacity(points.len());
        let mut total = 0.0f32;
        arc.push(0.0);
        for w in points.windows(2) {
            total += (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
            arc.push(total);
        }
        let mut corners = Vec::new();
        let mut incoming: Option<f32> = None;
        for (i, w) in points.windows(2).enumerate() {
            let (dx, dy) = (w[1].x - w[0].x, w[1].y - w[0].y);
            if dx.hypot(dy) <= f32::EPSILON {
                continue;
            }
            let heading = dy.atan2(dx);
            if let Some(before) = incoming {
                let mut turn = (heading - before).abs();
                if turn > std::f32::consts::PI {
                    turn = std::f32::consts::TAU - turn;
                }
                if turn >= CORNER_TURN {
                    corners.push(arc[i]);
                }
            }
            incoming = Some(heading);
        }
        Self {
            points,
            arc,
            corners,
        }
    }

    fn length(&self) -> f32 {
        self.arc.last().copied().unwrap_or(0.0)
    }

    /// The segment `(i, i + 1)` that holds arc length `s` (a segment of non-zero length).
    fn segment(&self, s: f32) -> usize {
        let last = self.points.len().saturating_sub(2);
        let i = self
            .arc
            .partition_point(|a| *a <= s)
            .saturating_sub(1)
            .min(last);
        // Step over zero-length segments (repeated points) to one that has a direction.
        let mut j = i;
        while j < last && self.arc[j + 1] - self.arc[j] <= f32::EPSILON {
            j += 1;
        }
        if self.arc[j + 1] - self.arc[j] <= f32::EPSILON {
            j = i;
            while j > 0 && self.arc[j + 1] - self.arc[j] <= f32::EPSILON {
                j -= 1;
            }
        }
        j
    }

    /// The direction of travel at arc length `s`, radians.
    fn heading(&self, s: f32) -> f32 {
        let i = self.segment(s.clamp(0.0, self.length()));
        let (a, b) = (self.points[i], self.points[i + 1]);
        (b.y - a.y).atan2(b.x - a.x)
    }

    /// The point at arc length `s`, with the pressure and tilt interpolated.
    fn at(&self, s: f32) -> (f32, f32, f32, Option<(f32, f32)>) {
        let s = s.clamp(0.0, self.length());
        let i = self.segment(s);
        let (a, b) = (self.points[i], self.points[i + 1]);
        let len = self.arc[i + 1] - self.arc[i];
        let u = if len > f32::EPSILON {
            ((s - self.arc[i]) / len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let lerp = |p: f32, q: f32| p + (q - p) * u;
        let tilt = match (a.tilt, b.tilt) {
            (Some(ta), Some(tb)) => Some((lerp(ta.0, tb.0), lerp(ta.1, tb.1))),
            (t, None) | (None, t) => t,
        };
        (
            lerp(a.x, b.x),
            lerp(a.y, b.y),
            lerp(a.pressure, b.pressure),
            tilt,
        )
    }

    /// The pen's speed at arc length `s` for a cruising speed of `speed`.
    fn speed_at(&self, s: f32, speed: f32) -> f32 {
        let total = self.length();
        let window = CURVE_WINDOW.max(speed / PEN_RATE_HZ);
        let lo = (s - window).max(0.0);
        let hi = (s + window).min(total);
        let turn = if hi - lo > f32::EPSILON {
            let mut d = (self.heading(hi) - self.heading(lo)).abs();
            if d > std::f32::consts::PI {
                d = std::f32::consts::TAU - d;
            }
            let curvature = d / (hi - lo);
            if curvature > CRUISE_CURVATURE {
                (CRUISE_CURVATURE / curvature).cbrt().max(MIN_TURN_SHARE)
            } else {
                1.0
            }
        } else {
            1.0
        };
        let edge = s.min(total - s).max(0.0) / EASE_DISTANCE;
        let u = edge.min(1.0);
        let ease = EASE_START + (1.0 - EASE_START) * u * u * (3.0 - 2.0 * u);
        speed * turn * ease
    }
}

/// Sets each sample's pressure to `pressure(t)`, where `t` is how far along the stroke the
/// sample is (0 at the first, 1 at the last, by distance travelled). A stroke that never moves
/// takes `pressure(0)` throughout.
pub fn set_pressure_along(samples: &mut [TimedSample], pressure: impl Fn(f32) -> f32) {
    let mut along = Vec::with_capacity(samples.len());
    let mut total = 0.0f32;
    let mut prev: Option<(f32, f32)> = None;
    for s in samples.iter() {
        if let Some((x, y)) = prev {
            total += (s.x - x).hypot(s.y - y);
        }
        along.push(total);
        prev = Some((s.x, s.y));
    }
    for (s, a) in samples.iter_mut().zip(along) {
        let t = if total > f32::EPSILON { a / total } else { 0.0 };
        s.pressure = pressure(t.clamp(0.0, 1.0));
    }
}

/// Why pen input could not be timed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooManySamples(pub usize);

/// Walks `points` like a pen at a cruising speed of `speed` canvas pixels per second: samples
/// every 1 / [`PEN_RATE_HZ`] seconds along the polyline, with the pressure and tilt
/// interpolated between the given points. A path that never moves (a tap) keeps its points,
/// one per tablet sample.
///
/// # Errors
///
/// [`TooManySamples`] when the walk would need more than [`MAX_SAMPLES`] samples.
pub fn pace(points: &[PenPoint], speed: f32) -> Result<Vec<TimedSample>, TooManySamples> {
    let dt = 1.0 / PEN_RATE_HZ;
    let step_ms = 1000.0 / f64::from(PEN_RATE_HZ);
    let path = Path::new(points);
    let total = path.length();
    if points.len() < 2 || total <= f32::EPSILON {
        return Ok(points
            .iter()
            .enumerate()
            .map(|(i, p)| TimedSample {
                x: p.x,
                y: p.y,
                pressure: p.pressure,
                t_ms: i as f64 * step_ms,
                tilt: p.tilt,
            })
            .collect());
    }
    let speed = speed.clamp(MIN_SPEED, MAX_SPEED);
    let mut out = Vec::new();
    let push = |s: f32, t: f64, out: &mut Vec<TimedSample>| {
        let (x, y, pressure, tilt) = path.at(s);
        out.push(TimedSample {
            x,
            y,
            pressure,
            t_ms: t,
            tilt,
        });
    };
    let mut s = 0.0f32;
    let mut t = 0.0f64;
    let mut corners = path.corners.iter().copied().peekable();
    push(s, t, &mut out);
    while s < total {
        if out.len() >= MAX_SAMPLES {
            return Err(TooManySamples(MAX_SAMPLES));
        }
        let v = path.speed_at(s, speed).max(1.0);
        let next = s + v * dt;
        // A sample on each corner this step passes (unless one is already next to it), at
        // the time the pen reaches it; the regular samples go on from there.
        while let Some(&c) = corners.peek() {
            if c > next.min(total) {
                break;
            }
            corners.next();
            if c - s > CORNER_SNAP && next - c > CORNER_SNAP {
                push(c, t + f64::from((c - s) / v) * 1000.0, &mut out);
            }
        }
        if next >= total {
            t += f64::from((total - s) / v) * 1000.0;
            s = total;
        } else {
            t += step_ms;
            s = next;
        }
        push(s, t, &mut out);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_straight_line_is_sampled_at_the_tablet_rate() {
        let pts = [PenPoint::new(0.0, 0.0, 0.5), PenPoint::new(600.0, 0.0, 0.5)];
        let s = pace(&pts, 600.0).unwrap();
        // Steps are 5 ms apart (the last one shorter).
        for w in s.windows(2).take(s.len() - 2) {
            assert!((w[1].t_ms - w[0].t_ms - 5.0).abs() < 1e-6);
        }
        assert_eq!(s.first().unwrap().x, 0.0);
        assert!((s.last().unwrap().x - 600.0).abs() < 1e-3);
        // Easing in and out makes it slower than 1 s at 600 px/s.
        let ms = s.last().unwrap().t_ms;
        assert!(ms > 1000.0 && ms < 1300.0, "{ms}");
    }

    #[test]
    fn the_pen_slows_down_in_a_sharp_corner() {
        let pts = [
            PenPoint::new(0.0, 0.0, 0.5),
            PenPoint::new(200.0, 0.0, 0.5),
            PenPoint::new(200.0, 200.0, 0.5),
        ];
        let s = pace(&pts, 600.0).unwrap();
        let step = |i: usize| (s[i + 1].x - s[i].x).hypot(s[i + 1].y - s[i].y);
        let corner = s.iter().position(|p| p.x >= 199.0 && p.y > 0.5).unwrap();
        assert!(step(corner) < step(s.len() / 4) * 0.5);
    }

    #[test]
    fn a_fast_pen_lands_on_every_corner() {
        let pts = [
            PenPoint::new(0.0, 40.0, 0.5),
            PenPoint::new(120.0, 40.0, 0.5),
            PenPoint::new(120.0, 160.0, 0.5),
            PenPoint::new(10.0, 60.0, 0.5),
        ];
        for speed in [600.0, 3000.0, MAX_SPEED] {
            let s = pace(&pts, speed).unwrap();
            for corner in &pts[1..3] {
                assert!(
                    s.iter()
                        .any(|p| (p.x - corner.x).hypot(p.y - corner.y) <= CORNER_SNAP),
                    "no sample on ({}, {}) at {speed} px/s",
                    corner.x,
                    corner.y
                );
            }
            assert!(s.windows(2).all(|w| w[1].t_ms >= w[0].t_ms));
        }
    }

    #[test]
    fn a_fast_pen_slows_before_a_corner() {
        let pts = [
            PenPoint::new(0.0, 0.0, 0.5),
            PenPoint::new(300.0, 0.0, 0.5),
            PenPoint::new(300.0, 300.0, 0.5),
        ];
        let s = pace(&pts, 3000.0).unwrap();
        let step = |i: usize| (s[i + 1].x - s[i].x).hypot(s[i + 1].y - s[i].y);
        let before = s.iter().position(|p| p.x >= 290.0).unwrap() - 1;
        assert!(step(before) < step(s.len() / 6) * 0.8);
    }

    #[test]
    fn pressure_is_interpolated_along_the_path() {
        let pts = [PenPoint::new(0.0, 0.0, 0.2), PenPoint::new(100.0, 0.0, 0.8)];
        let s = pace(&pts, 300.0).unwrap();
        let mid = s.iter().find(|p| p.x >= 50.0).unwrap();
        assert!((mid.pressure - (0.2 + 0.6 * mid.x / 100.0)).abs() < 1e-4);
    }

    #[test]
    fn pressure_along_follows_the_distance_travelled() {
        // Two points only: the middle of the line still gets the middle of the profile.
        let pts = [PenPoint::new(0.0, 0.0, 0.5), PenPoint::new(300.0, 0.0, 0.5)];
        let mut s = pace(&pts, 600.0).unwrap();
        set_pressure_along(&mut s, |t| 1.0 - (2.0 * t - 1.0).abs());
        assert_eq!(s[0].pressure, 0.0);
        assert!(s.last().unwrap().pressure.abs() < 1e-6);
        let mid = s.iter().find(|p| p.x >= 150.0).unwrap();
        assert!(mid.pressure > 0.95, "{}", mid.pressure);
    }

    #[test]
    fn a_tap_keeps_its_points() {
        let pts = [PenPoint::new(5.0, 5.0, 0.3), PenPoint::new(5.0, 5.0, 0.6)];
        let s = pace(&pts, 600.0).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].t_ms, 5.0);
    }
}
