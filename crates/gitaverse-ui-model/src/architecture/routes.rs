//! The route of a link between two cards (ui-spec.md section 5.2).
//!
//! A link leaves the side of its source that faces the target and enters the side of the
//! target that faces the source. Between neighbouring lanes it is one cubic curve; where it
//! passes a lane it does not belong to, it runs straight through the gap between two cards of
//! that lane (or before the first, or after the last), choosing the gap nearest to the straight
//! line between its ends. A link between two parts of one lane leaves and enters on the lane's
//! far side, bulging [`BULGE`] pixels.
//!
//! The same function routes a link between any two rectangles, so a transition can route the
//! links of moving cards at every frame. A route carries a table of cumulative lengths, so that
//! a point at a fraction of its length ([`point_at`]) is cheap and evenly spaced.

use crate::graph::{PathCommand, Point};

use super::layout::{Orientation, Rect};

/// The length of an arrowhead, along the link.
pub const ARROW_LEN: f64 = 8.0;
/// The width of an arrowhead, across the link.
pub const ARROW_WIDTH: f64 = 8.0;
/// How far a link between two parts of one lane bulges out of the lane.
pub const BULGE: f64 = 30.0;
/// How far before and after a passed lane a link's straight run starts and ends.
pub const LANE_CLEAR: f64 = 12.0;
/// Where the gap before the first and after the last card of a lane lies, from that card.
pub const EDGE_GAP: f64 = 14.0;
/// How far a link's ends sit from the middle of a card's side: a link that goes forward (to a
/// later lane) sits above (or left of) the middle, one that goes back below (or right of) it,
/// so that the two links of a pair that call each other do not cover each other.
pub const SIDE_OFFSET: f64 = 6.0;
/// The samples per cubic curve of a route's length table.
pub const SAMPLES_PER_CURVE: usize = 16;

/// The cards of one lane, for routing: the lane's extent across the lanes (`start..end`: x for
/// columns, y for bands) and the spans its cards take along the lane (y for columns, x for
/// bands), sorted and not overlapping.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LaneCards {
    /// Where the lane starts, across the lanes.
    pub start: f64,
    /// Where it ends.
    pub end: f64,
    /// The cards' spans along the lane, in order.
    pub cards: Vec<(f64, f64)>,
}

/// A link's route: its path, its arrowhead, its middle and its length table.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    /// The path, starting with a [`PathCommand::MoveTo`].
    pub path: Vec<PathCommand>,
    /// The arrowhead: its tip (on the target's edge), then the two corners of its base.
    pub arrow: [Point; 3],
    /// The point at half the length (a label and a status mark stand where the layout places
    /// them: `LabelPlaces`).
    pub mid: Point,
    /// The length of the path.
    pub length: f64,
    /// Cumulative lengths and the points they reach, from `(0, start)` to `(length, end)`,
    /// sampled at [`SAMPLES_PER_CURVE`] steps per curve.
    pub table: Vec<(f64, Point)>,
}

/// The point at `fraction` (0 to 1, clamped) of the route's length.
pub fn point_at(route: &Route, fraction: f64) -> Point {
    let Some((_, first)) = route.table.first() else {
        return Point { x: 0.0, y: 0.0 };
    };
    let f = if fraction.is_nan() {
        0.0
    } else {
        fraction.clamp(0.0, 1.0)
    };
    let d = f * route.length;
    if route.length <= 0.0 {
        return *first;
    }
    // The first sample at or past `d`.
    let i = route.table.partition_point(|(l, _)| *l < d);
    match (route.table.get(i.wrapping_sub(1)), route.table.get(i)) {
        (Some((l0, p0)), Some((l1, p1))) => {
            let span = l1 - l0;
            let t = if span > 0.0 { (d - l0) / span } else { 0.0 };
            lerp(*p0, *p1, t)
        }
        (None, Some((_, p))) | (Some((_, p)), None) => *p,
        (None, None) => *first,
    }
}

/// The route from the card `from` in lane `from_lane` to the card `to` in lane `to_lane`, past
/// the cards of `lanes` (indexed like the lanes), for lanes laid out in `orientation`.
pub fn route(
    from: Rect,
    to: Rect,
    from_lane: usize,
    to_lane: usize,
    lanes: &[LaneCards],
    orientation: Orientation,
) -> Route {
    // u runs across the lanes, v along them.
    let pt = |u: f64, v: f64| match orientation {
        Orientation::Columns => Point { x: u, y: v },
        Orientation::Bands => Point { x: v, y: u },
    };
    let across = |r: Rect| match orientation {
        Orientation::Columns => (r.x, r.x + r.w, r.y + r.h / 2.0),
        Orientation::Bands => (r.y, r.y + r.h, r.x + r.w / 2.0),
    };
    let (fu0, fu1, fv) = across(from);
    let (tu0, tu1, tv) = across(to);
    let mut path = Vec::new();
    let (tip_u, tip_v, dir) = if from_lane == to_lane {
        let (su, tu) = (fu1, tu1);
        path.push(PathCommand::MoveTo(pt(su, fv)));
        path.push(PathCommand::CubicTo(
            pt(su + BULGE, fv),
            pt(tu + BULGE, tv),
            pt(tu, tv),
        ));
        (tu, tv, -1.0)
    } else {
        let forward = to_lane > from_lane;
        let sgn = if forward { 1.0 } else { -1.0 };
        let off = -SIDE_OFFSET * sgn;
        let su = if forward { fu1 } else { fu0 };
        let tu = if forward { tu0 } else { tu1 };
        let (mut cu, mut cv) = (su, fv + off);
        let ev = tv + off;
        path.push(PathCommand::MoveTo(pt(cu, cv)));
        let between: Vec<usize> = if forward {
            (from_lane + 1..to_lane).collect()
        } else {
            (to_lane + 1..from_lane).rev().collect()
        };
        for l in between {
            let Some(lane) = lanes.get(l) else {
                continue;
            };
            let (enter, exit) = if forward {
                (lane.start - LANE_CLEAR, lane.end + LANE_CLEAR)
            } else {
                (lane.end + LANE_CLEAR, lane.start - LANE_CLEAR)
            };
            let mid = f64::midpoint(lane.start, lane.end);
            let want = if (tu - cu).abs() > f64::EPSILON {
                cv + (ev - cv) * ((mid - cu) / (tu - cu))
            } else {
                cv
            };
            let gv = nearest_gap(lane, want);
            let m = (enter - cu) * 0.5;
            path.push(PathCommand::CubicTo(
                pt(cu + m, cv),
                pt(enter - m, gv),
                pt(enter, gv),
            ));
            path.push(PathCommand::LineTo(pt(exit, gv)));
            cu = exit;
            cv = gv;
        }
        let m = (tu - cu) * 0.5;
        path.push(PathCommand::CubicTo(
            pt(cu + m, cv),
            pt(tu - m, ev),
            pt(tu, ev),
        ));
        (tu, ev, sgn)
    };
    let half = ARROW_WIDTH / 2.0;
    let arrow = [
        pt(tip_u, tip_v),
        pt(tip_u - dir * ARROW_LEN, tip_v - half),
        pt(tip_u - dir * ARROW_LEN, tip_v + half),
    ];
    let table = length_table(&path);
    let length = table.last().map_or(0.0, |(l, _)| *l);
    let mut out = Route {
        path,
        arrow,
        mid: Point { x: 0.0, y: 0.0 },
        length,
        table,
    };
    out.mid = point_at(&out, 0.5);
    out
}

/// The gap of `lane` nearest to `want`: before the first card, between two cards, or after the
/// last; `want` itself when the lane holds no card. Ties go to the earlier gap.
pub(crate) fn nearest_gap(lane: &LaneCards, want: f64) -> f64 {
    let (Some(first), Some(last)) = (lane.cards.first(), lane.cards.last()) else {
        return want;
    };
    let mut gaps = vec![first.0 - EDGE_GAP];
    gaps.extend(lane.cards.windows(2).filter_map(|w| match w {
        [a, b] => Some(f64::midpoint(a.1, b.0)),
        _ => None,
    }));
    gaps.push(last.1 + EDGE_GAP);
    let mut best = first.0 - EDGE_GAP;
    for g in gaps {
        if (g - want).abs() < (best - want).abs() {
            best = g;
        }
    }
    best
}

/// The cumulative lengths of `path`: one sample per line, [`SAMPLES_PER_CURVE`] per curve.
fn length_table(path: &[PathCommand]) -> Vec<(f64, Point)> {
    let mut table: Vec<(f64, Point)> = Vec::new();
    let mut at = Point { x: 0.0, y: 0.0 };
    let mut total = 0.0;
    let mut push = |p: Point, at: &mut Point, table: &mut Vec<(f64, Point)>| {
        total += distance(*at, p);
        table.push((total, p));
        *at = p;
    };
    for c in path {
        match *c {
            PathCommand::MoveTo(p) => {
                if table.is_empty() {
                    table.push((0.0, p));
                }
                at = p;
            }
            PathCommand::LineTo(p) => push(p, &mut at, &mut table),
            PathCommand::CubicTo(c1, c2, p) => {
                let p0 = at;
                for k in 1..=SAMPLES_PER_CURVE {
                    let t = f64::from(u32::try_from(k).unwrap_or(0))
                        / f64::from(u32::try_from(SAMPLES_PER_CURVE).unwrap_or(1));
                    push(cubic(p0, c1, c2, p, t), &mut at, &mut table);
                }
            }
        }
    }
    table
}

/// The point at `t` of a cubic Bézier curve.
fn cubic(p0: Point, c1: Point, c2: Point, p1: Point, at: f64) -> Point {
    let rest = 1.0 - at;
    let w0 = rest * rest * rest;
    let w1 = 3.0 * rest * rest * at;
    let w2 = 3.0 * rest * at * at;
    let w3 = at * at * at;
    Point {
        x: w0 * p0.x + w1 * c1.x + w2 * c2.x + w3 * p1.x,
        y: w0 * p0.y + w1 * c1.y + w2 * c2.y + w3 * p1.y,
    }
}

fn lerp(a: Point, b: Point, t: f64) -> Point {
    Point {
        x: a.x + (b.x - a.x) * t,
        y: a.y + (b.y - a.y) * t,
    }
}

/// The distance between two points.
pub(crate) fn distance(a: Point, b: Point) -> f64 {
    (b.x - a.x).hypot(b.y - a.y)
}

#[cfg(test)]
#[path = "routes_tests.rs"]
mod tests;
