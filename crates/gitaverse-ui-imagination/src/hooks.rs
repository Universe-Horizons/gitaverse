//! Hook removal: the backward skid at a stroke's tips.
//!
//! When a pen lands or lifts, its tip often skids a pixel or two the wrong way. On a plain line
//! the hook hides inside the line's width; a tapered tip narrows to a point, so there it sticks
//! out as a knob or a spur. A hook is the pen skidding as it lands or lifts: a few pixels, a few
//! hundredths of a second, while the pressure is still coming up (or already going). The rule
//! checks all three, so a tip drawn on purpose that is longer or slower than a skid (the entry
//! stroke of a letter, the short leg of a tick drawn with care) stays. One as short and as
//! quick as a skid is cut like one, meant or not: a quick tick loses most of a short leg of a
//! few pixels. A mouse gives one pressure all along, which passes the pressure test, so there
//! only the length and the time tell.
//!
//! The rule reads a stroke's *raw points* (those of [`crate::steady`]: what the pen gave after
//! the pressure curve, [`crate::feel::Smoother`] and the minimum point distance), so the
//! averaging stabilizer then steadies a stroke without its start's hook (the editor cuts an end
//! hook when the pen lifts, from the stroke as it showed: [`crate::editor`]). Every length is in view
//! pixels (canvas pixels times the zoom), whatever the brush's size: a hook is the hand's, not
//! the brush's. `s` is the arc length along the raw points.
//!
//! - **The start** is judged once the stroke is `2 × REACH` long ([`REACH`]; a shorter stroke,
//!   or one of fewer than [`MIN_POINTS`] points, keeps its start). `H` is the unit chord from
//!   the first point at `s ≥ REACH` to the first at `s ≥ 2 × REACH` (to the point after the
//!   first when that is the same one). Among the points with `s ≤ REACH`, `B` is the one
//!   farthest back along `H` (the first of them, if several are). The points before `B` are a
//!   hook, and the stroke starts at `B`, when `B` lies more than [`MIN_BACK`] behind the first
//!   point along `H`, no point before `B` presses harder than `B` by more than
//!   [`PRESSURE_RISE`] (the pressure is still rising), and the pen reached `B` within
//!   [`MAX_TIME`] of touching down.
//! - **The end** is the mirror image, judged when the pen lifts, on what the start left: `H`
//!   runs from the first point at `s ≥ total − 2 × REACH` to the first at
//!   `s ≥ total − REACH`, `F` is the point farthest forward along `H` of those within `REACH`
//!   of the end, and the points after `F` are a hook when `F` lies more than [`MIN_BACK`] ahead
//!   of the last point, no point after `F` presses harder than `F` by more than
//!   [`PRESSURE_RISE`], and the pen left `F` at most [`MAX_TIME`] before it lifted (it leaves
//!   a point with the first sample it gives at the minimum point distance from it or farther:
//!   a pen that rests at the end of a line leaves it when it skids, not when it got there).
//!
//! Only a tip that first runs backwards, briefly, is cut. A broader rule (any sharp turn near a
//! tip) cut real parts of small letters, and one whose reach grew with the brush and had no time
//! limit would have cut the short leg of a tick drawn with a wide marker.
//!
//! The arithmetic is `f64`, on the `f32` the points hold. The rule is the reference the design
//! was checked with on a real hand's strokes (`hooks_rule.py`; the stroke scorecard measures
//! hooks the same way, with 5 ms a point in place of the times).

use std::time::Duration;

use crate::model::StrokePoint;

/// How far from a tip a hook may reach, and over which the stroke's heading after (before) it
/// is taken, view pixels.
pub const REACH: f32 = 6.0;
/// How far behind the first point (ahead of the last) a tip must run to be a hook, view pixels.
pub const MIN_BACK: f32 = 0.3;
/// How much harder than the hook's last point (the end's first) a point of the hook may press:
/// more, and the pressure was not still rising (already falling), so the tip was drawn.
pub const PRESSURE_RISE: f32 = 0.02;
/// The longest a hook lasts: from the touch-down to the start's last hook point, and from the
/// end's first hook point to the lift.
pub const MAX_TIME: Duration = Duration::from_millis(50);
/// The fewest points of a stroke whose tips are judged.
pub const MIN_POINTS: usize = 4;

/// The start hook of a stroke being drawn, whose raw points so far are `points` (canvas
/// pixels) drawn at `zoom` (view pixels per canvas pixel); `reached(i)` is how long after the
/// pen touched down it reached point `i`.
///
/// `None` while it cannot be judged for good: the stroke has fewer than [`MIN_POINTS`] points,
/// or no point yet at `2 × REACH`, or none after the first at `REACH`. Then `Some(k)`: the
/// first `k` points are a hook (0 for none). That answer reads only points that are already
/// there, so it is what [`start_of_finished`] gives the stroke however it goes on (its points
/// and their pressures staying as they are).
pub fn start(
    points: &[StrokePoint],
    zoom: f32,
    reached: impl Fn(usize) -> Duration,
) -> Option<usize> {
    let reach = reach_at(zoom);
    let arc = arcs(points);
    if points.len() < MIN_POINTS {
        return None;
    }
    let first = arc.partition_point(|s| *s < reach);
    let far = arc.partition_point(|s| *s < 2.0 * reach).max(first + 1);
    if far >= points.len() {
        return None;
    }
    Some(start_hook(points, &arc, zoom, &reached))
}

/// The start hook of a finished stroke (see [`start`]): how many of its first points are a
/// hook, 0 for none and for a stroke shorter than `2 × REACH` or of fewer than [`MIN_POINTS`]
/// points.
pub fn start_of_finished(
    points: &[StrokePoint],
    zoom: f32,
    reached: impl Fn(usize) -> Duration,
) -> usize {
    let arc = arcs(points);
    match arc.last() {
        Some(total) if points.len() >= MIN_POINTS && *total >= 2.0 * reach_at(zoom) => {
            start_hook(points, &arc, zoom, &reached)
        }
        _ => 0,
    }
}

/// The end hook of a finished stroke whose raw points are `points` (canvas pixels, after its
/// start hook is gone), drawn at `zoom`; `left(i)` is how long before the pen lifted it left
/// point `i` (gave its last sample within the minimum point distance of it: a pen that rests
/// at a point leaves it when it moves on, not when it got there). How many of its last points are a hook: 0 for none and for a stroke shorter than
/// `2 × REACH` or of fewer than [`MIN_POINTS`] points.
pub fn end(points: &[StrokePoint], zoom: f32, left: impl Fn(usize) -> Duration) -> usize {
    let reach = reach_at(zoom);
    let arc = arcs(points);
    let n = points.len();
    let (Some(total), Some(last)) = (arc.last().copied(), points.last()) else {
        return 0;
    };
    if n < MIN_POINTS || total < 2.0 * reach {
        return 0;
    }
    let Some(h) = heading(points, &arc, total - 2.0 * reach, total - reach) else {
        return 0;
    };
    // The first point farthest forward along the heading the stroke arrives with.
    let within = arc.partition_point(|s| total - *s > reach);
    let (mut ahead, mut f) = (f64::NEG_INFINITY, n - 1);
    for (k, point) in points.iter().enumerate().skip(within) {
        let along = along(point, last, h);
        if along > ahead {
            (ahead, f) = (along, k);
        }
    }
    let min_back = f64::from(MIN_BACK) / zoom_of(zoom);
    if f == n - 1 || ahead <= min_back {
        return 0;
    }
    let pressed = f64::from(points[f].pressure) + f64::from(PRESSURE_RISE);
    if points[f + 1..]
        .iter()
        .any(|p| f64::from(p.pressure) > pressed)
    {
        return 0;
    }
    if left(f) > MAX_TIME {
        return 0;
    }
    n - 1 - f
}

/// Both hooks of a finished stroke, as the editor takes them off: the start's
/// ([`start_of_finished`]), then the end's of what is left ([`end`]). `times[i]` is how long
/// after the touch-down the pen reached point `i`, `left[i]` when it left it (see [`end`]),
/// and `lift` when it lifted, on the same clock. Returns how many first and how many last
/// points are hooks.
pub fn cut(
    points: &[StrokePoint],
    zoom: f32,
    times: &[Duration],
    left: &[Duration],
    lift: Duration,
) -> (usize, usize) {
    let at = |i: usize| times.get(i).copied().unwrap_or(Duration::MAX);
    let start = start_of_finished(points, zoom, at);
    let rest = points.get(start..).unwrap_or_default();
    let end = end(rest, zoom, |i| {
        left.get(start + i)
            .map_or(Duration::MAX, |at| lift.saturating_sub(*at))
    });
    (start, end)
}

/// The start's hook, on a stroke long enough to judge (`arc` its arc lengths).
fn start_hook(
    points: &[StrokePoint],
    arc: &[f64],
    zoom: f32,
    reached: &impl Fn(usize) -> Duration,
) -> usize {
    let reach = reach_at(zoom);
    let (Some(h), Some(first)) = (heading(points, arc, reach, 2.0 * reach), points.first()) else {
        return 0;
    };
    // The first point farthest back along the heading the stroke settles into.
    let (mut back, mut b) = (0.0, 0);
    for (k, (point, s)) in points.iter().zip(arc).enumerate() {
        if *s > reach {
            break;
        }
        let along = along(point, first, h);
        if along < back {
            (back, b) = (along, k);
        }
    }
    let min_back = f64::from(MIN_BACK) / zoom_of(zoom);
    if b == 0 || back >= -min_back {
        return 0;
    }
    let pressed = f64::from(points[b].pressure) + f64::from(PRESSURE_RISE);
    if points[..b].iter().any(|p| f64::from(p.pressure) > pressed) {
        return 0;
    }
    if reached(b) > MAX_TIME {
        return 0;
    }
    b
}

/// The arc length at each point, canvas pixels.
fn arcs(points: &[StrokePoint]) -> Vec<f64> {
    let mut arc = Vec::with_capacity(points.len());
    let mut s = 0.0;
    for (k, point) in points.iter().enumerate() {
        if let Some(before) = k.checked_sub(1).and_then(|b| points.get(b)) {
            s += (f64::from(point.x) - f64::from(before.x))
                .hypot(f64::from(point.y) - f64::from(before.y));
        }
        arc.push(s);
    }
    arc
}

/// The unit chord from the first point at arc `from` or beyond to the first at `to` or beyond,
/// kept within the stroke (the first no further than the point before the last, the second
/// after the first): `None` when the two points coincide. `points` has at least two points.
fn heading(points: &[StrokePoint], arc: &[f64], from: f64, to: f64) -> Option<(f64, f64)> {
    let last = points.len().checked_sub(1)?;
    let near = arc.partition_point(|s| *s < from).min(last.checked_sub(1)?);
    let far = arc.partition_point(|s| *s < to).min(last).max(near + 1);
    let (a, b) = (points.get(near)?, points.get(far)?);
    let (dx, dy) = (
        f64::from(b.x) - f64::from(a.x),
        f64::from(b.y) - f64::from(a.y),
    );
    let length = dx.hypot(dy);
    (length > 1e-9).then(|| (dx / length, dy / length))
}

/// How far `point` lies from `from` along the unit direction `h`.
fn along(point: &StrokePoint, from: &StrokePoint, h: (f64, f64)) -> f64 {
    (f64::from(point.x) - f64::from(from.x)) * h.0 + (f64::from(point.y) - f64::from(from.y)) * h.1
}

/// View pixels per canvas pixel (1 for a zoom that is not a usable number).
fn zoom_of(zoom: f32) -> f64 {
    if zoom.is_finite() && zoom > 1e-3 {
        f64::from(zoom)
    } else {
        1.0
    }
}

/// [`REACH`] in canvas pixels at `zoom`.
fn reach_at(zoom: f32) -> f64 {
    f64::from(REACH) / zoom_of(zoom)
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::float_cmp,
    reason = "test data: small counts, exact comparisons of given points"
)]
mod tests {
    use super::*;

    /// 5 ms a point: the pen's 200 samples a second.
    fn every_5ms(i: usize) -> Duration {
        Duration::from_millis(5 * u64::try_from(i).unwrap())
    }

    fn points(xyp: &[(f32, f32, f32)]) -> Vec<StrokePoint> {
        xyp.iter()
            .map(|(x, y, p)| StrokePoint::new(*x, *y, *p))
            .collect()
    }

    /// A straight line along x from `x0`, a point every `step` px, at `pressure`.
    fn line(x0: f32, step: f32, count: usize, pressure: f32) -> Vec<(f32, f32, f32)> {
        (0..count)
            .map(|i| (x0 + step * i as f32, 50.0, pressure))
            .collect()
    }

    /// Both hooks of a finished stroke with a point every 5 ms.
    fn both(xyp: &[(f32, f32, f32)], zoom: f32) -> (usize, usize) {
        let times: Vec<Duration> = (0..xyp.len()).map(every_5ms).collect();
        let lift = every_5ms(xyp.len().saturating_sub(1));
        cut(&points(xyp), zoom, &times, &times, lift)
    }

    /// A landing skid: two points that run 1.2 px back as the pressure rises, then the line.
    fn skid_then_line() -> Vec<(f32, f32, f32)> {
        let mut s = vec![(21.2, 50.0, 0.2), (20.6, 50.0, 0.3)];
        s.extend(line(20.0, 1.0, 30, 0.6));
        s
    }

    #[test]
    fn a_backward_hook_at_either_end_is_cut() {
        // The start: the two points before the line's first are the hook.
        assert_eq!(both(&skid_then_line(), 1.0), (2, 0));
        // The end: the pen runs on to 49, then skids 1.5 px back as it lifts.
        let mut s = line(20.0, 1.0, 30, 0.6);
        s.extend([(48.2, 50.0, 0.5), (47.5, 50.0, 0.3)]);
        assert_eq!(both(&s, 1.0), (0, 2));
        // Both at once, the end judged on what the start left.
        let mut s = skid_then_line();
        s.extend([(48.2, 50.0, 0.5), (47.5, 50.0, 0.3)]);
        assert_eq!(both(&s, 1.0), (2, 2));
    }

    #[test]
    fn a_tip_that_curls_sideways_or_barely_moves_back_stays() {
        // Sideways: the first points lie 2 px off the line, none behind its start.
        let mut s = vec![(20.0, 52.0, 0.2), (20.0, 51.0, 0.3)];
        s.extend(line(20.0, 1.0, 30, 0.6));
        assert_eq!(both(&s, 1.0), (0, 0));
        // 0.25 px back is under the least a hook runs back.
        let mut s = vec![(20.25, 50.0, 0.2)];
        s.extend(line(20.0, 1.0, 30, 0.6));
        assert_eq!(both(&s, 1.0), (0, 0));
    }

    #[test]
    fn a_tip_drawn_with_the_pressure_already_up_stays() {
        // The start skids back while the pressure falls: the pen was already pressing.
        let mut s = vec![(21.2, 50.0, 0.7), (20.6, 50.0, 0.65)];
        s.extend(line(20.0, 1.0, 30, 0.6));
        assert_eq!(both(&s, 1.0), (0, 0));
        // Within the tolerance it is still rising.
        let mut s = vec![(21.2, 50.0, 0.615), (20.6, 50.0, 0.61)];
        s.extend(line(20.0, 1.0, 30, 0.6));
        assert_eq!(both(&s, 1.0), (2, 0));
        // The end turns back while the pressure rises: the hand pressed on.
        let mut s = line(20.0, 1.0, 30, 0.6);
        s.extend([(48.2, 50.0, 0.7), (47.5, 50.0, 0.8)]);
        assert_eq!(both(&s, 1.0), (0, 0));
    }

    #[test]
    fn a_short_stroke_and_a_tap_keep_their_tips() {
        // 11 px with a skid: shorter than twice the reach.
        let mut s = vec![(21.2, 50.0, 0.2), (20.6, 50.0, 0.3)];
        s.extend(line(20.0, 1.0, 10, 0.6));
        assert_eq!(both(&s, 1.0), (0, 0));
        let mut s = vec![(21.2, 50.0, 0.2), (20.6, 50.0, 0.3)];
        s.extend(line(20.0, 1.0, 12, 0.6));
        assert_eq!(both(&s, 1.0), (2, 0), "12.2 px: long enough");
        // A tap, and a stroke of three points however long.
        assert_eq!(both(&[(20.0, 50.0, 0.4)], 1.0), (0, 0));
        assert_eq!(
            both(
                &[(21.0, 50.0, 0.2), (20.0, 50.0, 0.3), (60.0, 50.0, 0.6)],
                1.0
            ),
            (0, 0)
        );
        assert_eq!(both(&[], 1.0), (0, 0));
    }

    #[test]
    fn a_turn_back_in_the_middle_of_a_stroke_is_not_a_hook() {
        // Out 30 px and back 30 px: each tip runs straight, the turn is in the middle.
        let mut s = line(20.0, 1.0, 31, 0.6);
        s.extend((1..=30).map(|i| (50.0 - i as f32, 51.0, 0.6)));
        assert_eq!(both(&s, 1.0), (0, 0));
        // Back 14 px from the turn: the end's heading is the way back, and the tip runs it.
        let mut s = line(20.0, 1.0, 31, 0.6);
        s.extend((1..=14).map(|i| (50.0 - i as f32, 50.5, 0.6)));
        assert_eq!(both(&s, 1.0), (0, 0));
    }

    #[test]
    fn a_tick_drawn_on_purpose_stays_and_a_quick_skid_goes() {
        // The reference's last lines: an 8 px short leg in 20 points, then a long leg.
        let mut tick: Vec<(f32, f32, f32)> = (0..21)
            .map(|i| {
                let i = i as f32;
                (100.0 + i * 0.4, 100.0 + i * 0.4, 0.3 + 0.02 * i)
            })
            .collect();
        tick.extend((1..40).map(|i| {
            let i = i as f32;
            (108.0 + i, 108.0 - i * 2.0, 0.7)
        }));
        assert_eq!(both(&tick, 1.0), (0, 0));
        // A 3 px skid of 5 points, then the same long leg.
        let mut skid: Vec<(f32, f32, f32)> = (0..6)
            .map(|i| {
                let i = i as f32;
                (100.0 + i * 0.6, 100.0 + i * 0.6, 0.3 + 0.08 * i)
            })
            .collect();
        skid.extend((1..40).map(|i| {
            let i = i as f32;
            (103.0 + i, 103.0 - i * 2.0, 0.75)
        }));
        assert_eq!(both(&skid, 1.0), (5, 0));
    }

    #[test]
    fn a_hook_lasts_at_most_fifty_milliseconds() {
        let s = points(&skid_then_line());
        let lift = every_5ms(s.len() - 1);
        // The pen reached the line's first point 10 ms after the touch-down: a hook.
        let times: Vec<Duration> = (0..s.len()).map(every_5ms).collect();
        assert_eq!(cut(&s, 1.0, &times, &times, lift), (2, 0));
        // At 50 ms still; at 55 ms the pen dwelt there, and drew it.
        for (at, hook) in [(50, 2), (55, 0)] {
            let mut slow = times.clone();
            slow[2] = Duration::from_millis(at);
            assert_eq!(cut(&s, 1.0, &slow, &slow, lift).0, hook, "{at} ms");
        }
        // The end: the pen left the line's last point 50 ms before it lifted, or 55.
        let mut s = line(20.0, 1.0, 30, 0.6);
        s.extend([(48.2, 50.0, 0.5), (47.5, 50.0, 0.3)]);
        let s = points(&s);
        let times: Vec<Duration> = (0..s.len()).map(every_5ms).collect();
        let left = times[29];
        for (lift, hook) in [(50, 2), (55, 0)] {
            assert_eq!(
                cut(&s, 1.0, &times, &times, left + Duration::from_millis(lift)).1,
                hook,
                "{lift} ms"
            );
        }
        // The pen reached that point long before the lift but rested there: the time counts
        // from when it left it.
        // It rests 200 ms at the line's last point, then skids back in 10 ms.
        let mut reached = times.clone();
        reached[30] += Duration::from_millis(200);
        reached[31] += Duration::from_millis(200);
        let lift = reached[31];
        let mut left = reached.clone();
        left[29] = reached[30].saturating_sub(Duration::from_millis(5));
        assert_eq!(cut(&s, 1.0, &reached, &left, lift).1, 2);
        assert_eq!(
            cut(&s, 1.0, &reached, &reached, lift).1,
            0,
            "from when it got there"
        );
    }

    #[test]
    fn the_reach_is_in_view_pixels_whatever_the_brush() {
        // At 200 % a skid of 1.2 canvas pixels is 2.4 view pixels long: still a hook. The
        // stroke needs 12 view pixels, 6 canvas pixels.
        let mut s = vec![(21.2, 50.0, 0.2), (20.6, 50.0, 0.3)];
        s.extend(line(20.0, 0.5, 14, 0.6));
        assert_eq!(both(&s, 2.0), (2, 0));
        assert_eq!(both(&s, 1.0), (0, 0), "6.5 px is short at 100 %");
        // At 20 % the same skid is 0.24 view pixels: under the least a hook runs back.
        let mut s = vec![(21.2, 50.0, 0.2), (20.6, 50.0, 0.3)];
        s.extend(line(20.0, 2.0, 40, 0.6));
        assert_eq!(both(&s, 0.2), (0, 0));
        assert_eq!(both(&s, 1.0), (2, 0));
    }

    #[test]
    fn the_start_judged_while_drawing_is_the_finished_strokes() {
        let mut tick: Vec<(f32, f32, f32)> = vec![(21.2, 50.0, 0.2), (20.6, 50.0, 0.3)];
        tick.extend((0..8).map(|i| (20.0 + 0.8 * i as f32, 50.0 + 0.3 * i as f32, 0.5)));
        tick.extend((1..20).map(|i| (25.6 + i as f32, 52.1 - 1.5 * i as f32, 0.7)));
        for whole in [skid_then_line(), tick] {
            let whole = points(&whole);
            let mut judged = None;
            for n in 1..=whole.len() {
                let prefix = &whole[..n];
                match start(prefix, 1.0, every_5ms) {
                    None => assert!(judged.is_none(), "{n} points: judged before"),
                    Some(k) => {
                        judged.get_or_insert(k);
                        assert_eq!(Some(k), judged, "{n} points");
                    }
                }
                if let Some(k) = judged {
                    assert_eq!(start_of_finished(prefix, 1.0, every_5ms), k, "{n} points");
                }
            }
            assert!(judged.is_some());
        }
    }

    #[test]
    fn the_start_waits_for_a_point_past_each_reach() {
        // The same point is the first at 6 px and at 12 px: the heading needs the next one.
        let s = points(&[
            (21.0, 50.0, 0.2),
            (20.0, 50.0, 0.3),
            (20.5, 50.0, 0.5),
            (34.0, 50.0, 0.6),
        ]);
        assert_eq!(start(&s, 1.0, every_5ms), None);
        assert_eq!(start_of_finished(&s, 1.0, every_5ms), 1);
        let mut more = s.clone();
        more.push(StrokePoint::new(35.0, 40.0, 0.6));
        assert!(start(&more, 1.0, every_5ms).is_some());
    }

    #[test]
    fn points_that_are_not_numbers_do_not_stop_the_rule() {
        let mut s = points(&skid_then_line());
        s[5].x = f32::NAN;
        s[9].y = f32::INFINITY;
        let times: Vec<Duration> = (0..s.len()).map(every_5ms).collect();
        let _ = cut(&s, 1.0, &times, &times, Duration::from_millis(200));
        let _ = start(&s, f32::NAN, every_5ms);
        let _ = end(&s, 0.0, |_| Duration::ZERO);
    }
}
