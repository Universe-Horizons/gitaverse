//! Routes: facing sides, one curve between neighbouring lanes, straight runs in the gaps of a
//! passed lane, the bulge of a same-lane link, the arrowhead and the length table.

#![expect(
    clippy::many_single_char_names,
    reason = "tests: points and rectangles read best as a, b, p, q"
)]

use proptest::prelude::*;

use super::*;

fn rect(x: f64, y: f64) -> Rect {
    Rect {
        x,
        y,
        w: 196.0,
        h: 66.0,
    }
}

fn lane(x: f64, cards: &[f64]) -> LaneCards {
    LaneCards {
        start: x,
        end: x + 196.0,
        cards: cards.iter().map(|y| (*y, y + 66.0)).collect(),
    }
}

fn end_of(r: &Route) -> Point {
    match r.path.last() {
        Some(PathCommand::LineTo(p) | PathCommand::CubicTo(_, _, p) | PathCommand::MoveTo(p)) => *p,
        None => panic!("an empty route"),
    }
}

fn start_of(r: &Route) -> Point {
    match r.path.first() {
        Some(PathCommand::MoveTo(p)) => *p,
        other => panic!("a route starts with a move: {other:?}"),
    }
}

#[test]
fn neighbouring_lanes_are_joined_by_one_curve_between_facing_sides() {
    let (a, b) = (rect(24.0, 76.0), rect(284.0, 172.0));
    let lanes = [lane(24.0, &[76.0]), lane(284.0, &[172.0])];
    let r = route(a, b, 0, 1, &lanes, Orientation::Columns);
    assert_eq!(r.path.len(), 2);
    assert!(matches!(r.path[1], PathCommand::CubicTo(..)));
    let (s, e) = (start_of(&r), end_of(&r));
    assert!((s.x - a.right()).abs() < 1e-9, "leaves the right side");
    assert!((e.x - b.x).abs() < 1e-9, "enters the left side");
    assert!(a.y < s.y && s.y < a.bottom());
    // The arrowhead's tip is on the target's edge, its base 8 back and 8 wide.
    assert_eq!(r.arrow[0], e);
    assert!(b.contains(r.arrow[0]));
    assert!((r.arrow[1].x - (e.x - ARROW_LEN)).abs() < 1e-9);
    assert!((r.arrow[2].y - r.arrow[1].y - ARROW_WIDTH).abs() < 1e-9);
    // Going back, from the right lane to the left one: the other sides, the other offset.
    let back = route(b, a, 1, 0, &lanes, Orientation::Columns);
    assert!((start_of(&back).x - b.x).abs() < 1e-9);
    assert!((end_of(&back).x - a.right()).abs() < 1e-9);
    assert!((back.arrow[1].x - (a.right() + ARROW_LEN)).abs() < 1e-9);
    assert!(
        (start_of(&back).y - start_of(&r).y).abs() > 1.0,
        "a pair does not overlap"
    );
}

#[test]
fn bands_leave_the_bottom_and_enter_the_top() {
    let a = Rect {
        x: 36.0,
        y: 76.0,
        w: 204.0,
        h: 50.0,
    };
    let b = Rect {
        x: 268.0,
        y: 156.0,
        w: 204.0,
        h: 50.0,
    };
    let bands = [
        LaneCards {
            start: 76.0,
            end: 126.0,
            cards: vec![(36.0, 240.0)],
        },
        LaneCards {
            start: 156.0,
            end: 206.0,
            cards: vec![(268.0, 472.0)],
        },
    ];
    let r = route(a, b, 0, 1, &bands, Orientation::Bands);
    assert!((start_of(&r).y - a.bottom()).abs() < 1e-9);
    assert!((end_of(&r).y - b.y).abs() < 1e-9);
    assert!(b.contains(r.arrow[0]));
    assert!((r.arrow[1].y - (b.y - ARROW_LEN)).abs() < 1e-9);
}

#[test]
fn a_link_within_a_lane_bulges_on_its_far_side() {
    let (a, b) = (rect(24.0, 76.0), rect(24.0, 172.0));
    let lanes = [lane(24.0, &[76.0, 172.0])];
    let r = route(a, b, 0, 0, &lanes, Orientation::Columns);
    let PathCommand::CubicTo(c1, c2, e) = r.path[1] else {
        panic!("a curve");
    };
    assert!((start_of(&r).x - a.right()).abs() < 1e-9);
    assert!((c1.x - (a.right() + BULGE)).abs() < 1e-9);
    assert!((c2.x - (b.right() + BULGE)).abs() < 1e-9);
    assert!((e.x - b.right()).abs() < 1e-9);
    // The arrowhead points back into the card.
    assert!(r.arrow[1].x > r.arrow[0].x);
    assert!(b.contains(r.arrow[0]));
}

#[test]
fn a_link_that_passes_a_lane_runs_through_the_nearest_gap() {
    let a = rect(24.0, 76.0);
    let c = rect(544.0, 76.0);
    // The middle lane has cards at 76 and 172: the gap before the first is at 62, between them
    // at 157, after the last at 252.
    let lanes = [
        lane(24.0, &[76.0]),
        lane(284.0, &[76.0, 172.0]),
        lane(544.0, &[76.0]),
    ];
    let r = route(a, c, 0, 2, &lanes, Orientation::Columns);
    let runs: Vec<(Point, Point)> = r
        .path
        .windows(2)
        .filter_map(|w| match (&w[0], &w[1]) {
            (PathCommand::CubicTo(_, _, p) | PathCommand::MoveTo(p), PathCommand::LineTo(q)) => {
                Some((*p, *q))
            }
            _ => None,
        })
        .collect();
    assert_eq!(runs.len(), 1);
    let (p, q) = runs[0];
    assert!((p.y - q.y).abs() < 1e-9, "the run is straight");
    assert!((p.x - (284.0 - LANE_CLEAR)).abs() < 1e-9);
    assert!((q.x - (480.0 + LANE_CLEAR)).abs() < 1e-9);
    assert!(
        (p.y - (76.0 - EDGE_GAP)).abs() < 1e-9,
        "nearest gap: {}",
        p.y
    );
    // Further down, the gap between the two cards is nearest.
    let low = route(
        rect(24.0, 140.0),
        rect(544.0, 140.0),
        0,
        2,
        &lanes,
        Orientation::Columns,
    );
    let ys: Vec<f64> = low
        .path
        .iter()
        .filter_map(|c| match c {
            PathCommand::LineTo(p) => Some(p.y),
            _ => None,
        })
        .collect();
    assert_eq!(ys, [157.0]);
}

#[test]
fn point_at_reads_the_length_table_evenly() {
    let lanes = [
        lane(24.0, &[76.0]),
        lane(284.0, &[76.0, 172.0]),
        lane(544.0, &[300.0]),
    ];
    for r in [
        route(
            rect(24.0, 76.0),
            rect(544.0, 300.0),
            0,
            2,
            &lanes,
            Orientation::Columns,
        ),
        route(
            rect(284.0, 76.0),
            rect(284.0, 172.0),
            1,
            1,
            &lanes,
            Orientation::Columns,
        ),
        route(
            rect(24.0, 76.0),
            rect(284.0, 172.0),
            0,
            1,
            &lanes,
            Orientation::Columns,
        ),
    ] {
        assert_eq!(point_at(&r, 0.0), start_of(&r));
        assert_eq!(point_at(&r, 1.0), end_of(&r));
        assert_eq!(point_at(&r, -1.0), start_of(&r));
        assert_eq!(point_at(&r, 2.0), end_of(&r));
        assert_eq!(r.mid, point_at(&r, 0.5));
        assert!(r.length > 0.0);
        assert_eq!(r.table.first().map(|(l, _)| *l), Some(0.0));
        let n: u32 = 24;
        let points: Vec<Point> = (0..=n)
            .map(|k| point_at(&r, f64::from(k) / f64::from(n)))
            .collect();
        let steps: Vec<f64> = points.windows(2).map(|w| distance(w[0], w[1])).collect();
        let max = steps.iter().copied().fold(0.0, f64::max);
        let min = steps.iter().copied().fold(f64::MAX, f64::min);
        assert!((max - min) / max < 0.2, "steps from {min} to {max}");
    }
}

/// Cards along a lane: (first card's start, then pairs of gap and height).
fn cards_strategy() -> impl Strategy<Value = Vec<(f64, f64)>> {
    (
        40.0f64..200.0,
        proptest::collection::vec((4.0f64..80.0, 20.0f64..120.0), 0..8),
    )
        .prop_map(|(start, steps)| {
            let mut at = start;
            let mut out = Vec::new();
            for (gap, h) in steps {
                out.push((at, at + h));
                at += h + gap;
            }
            out
        })
}

proptest! {
    #[test]
    fn a_straight_run_never_crosses_a_card_of_the_lane_it_passes(
        middle in proptest::collection::vec(cards_strategy(), 1..4),
        from_y in 0.0f64..800.0,
        to_y in 0.0f64..800.0,
        bands in any::<bool>(),
    ) {
        let orientation = if bands { Orientation::Bands } else { Orientation::Columns };
        let width = 196.0;
        let mut lanes = vec![LaneCards { start: 24.0, end: 24.0 + width, cards: Vec::new() }];
        for (i, cards) in middle.iter().enumerate() {
            let start = 24.0 + f64::from(u32::try_from(i + 1).unwrap()) * (width + 64.0);
            lanes.push(LaneCards { start, end: start + width, cards: cards.clone() });
        }
        let last = 24.0 + f64::from(u32::try_from(middle.len() + 1).unwrap()) * (width + 64.0);
        lanes.push(LaneCards { start: last, end: last + width, cards: Vec::new() });
        let card = |u: f64, v: f64| match orientation {
            Orientation::Columns => Rect { x: u, y: v, w: width, h: 66.0 },
            Orientation::Bands => Rect { x: v, y: u, w: 66.0, h: width },
        };
        let to_lane = lanes.len() - 1;
        for (from, to, fl, tl) in [
            (card(24.0, from_y), card(last, to_y), 0, to_lane),
            (card(last, to_y), card(24.0, from_y), to_lane, 0),
        ] {
            let r = route(from, to, fl, tl, &lanes, orientation);
            let mut at = None;
            let mut runs = 0;
            for c in &r.path {
                match c {
                    PathCommand::MoveTo(p) | PathCommand::CubicTo(_, _, p) => at = Some(*p),
                    PathCommand::LineTo(q) => {
                        let p = at.unwrap();
                        let (pu, pv, qu, qv) = match orientation {
                            Orientation::Columns => (p.x, p.y, q.x, q.y),
                            Orientation::Bands => (p.y, p.x, q.y, q.x),
                        };
                        prop_assert!((pv - qv).abs() < 1e-9, "the run is straight");
                        let lo = pu.min(qu);
                        let hi = pu.max(qu);
                        let passed = lanes
                            .iter()
                            .find(|l| l.start > lo && l.end < hi)
                            .expect("a run passes a lane");
                        for (a, b) in &passed.cards {
                            prop_assert!(!(*a < pv && pv < *b), "the run at {pv} crosses {a}..{b}");
                        }
                        runs += 1;
                        at = Some(*q);
                    }
                }
            }
            prop_assert_eq!(runs, middle.len());
            prop_assert!(to.contains(r.arrow[0]));
        }
    }
}
