//! Where a link's label and its status mark stand: a part's own labels lie apart, the links that
//! share a run through a lane fan out, every place is one of the fractions, the same input gives
//! the same places, a label's width counts its prefix and each character by its kind, the queue's
//! labels keep off cards, badges and each other, no part's own label lies on its name, a badge
//! costs only over its card's right end, the cheaper of the two orders is kept, the marks keep
//! clear, and the dots pass under the shown labels.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty or a non-empty list reads best as is_empty"
)]

use std::collections::BTreeMap;
use std::sync::Arc;

use super::*;
use crate::architecture::tests::{ctr, model, rel, view_of};
use crate::architecture::{
    ArchEdge, ArchModel, ArchNode, ArchView, BADGE_REACH, CARD_H, CARD_NAME_ROW, CARD_W,
    COMPONENT_H, COMPONENT_W, Confidence, ContainerKind, Diagram, ElementId, FlowMark, Highlight,
    LABEL_CHAR, LABEL_CHAR_NARROW, LABEL_CHAR_WIDE, LABEL_FONT, LABEL_MIN_FONT, LABEL_PAD,
    LayoutOptions, NAME_EDGE, Origin, RelationKind, Route, Shape, Tone, arch_layout, compare,
    demo_baseline, demo_model, flow_marks, highlight, label_point, label_scale, label_text,
    label_width, link_marks, name_zone, outside_labels, shown_label_boxes,
};
use crate::graph::{PathCommand, Point};

/// The demo's Containers compared with its baseline (Since as the view opens).
fn since_containers() -> (ArchView, ArchLayout) {
    let shown = demo_model();
    let (d, merged) = compare(&demo_baseline(), &BTreeMap::new(), &shown);
    let l = arch_layout(
        &merged,
        Some(&d),
        Diagram::Containers,
        &LayoutOptions::default(),
    );
    let mut v = view_of(shown);
    v.diff = Some(Arc::new(d));
    v.merged = Some(Arc::new(merged));
    v.diagram = Diagram::Containers;
    v.layout = Some(Arc::new(l.clone()));
    (v, l)
}

/// The box of a label at 100 %: `label_w` by `LABEL_H`, centred on `p`.
fn label_box(w: f64, p: Point) -> Rect {
    scaled_box(w, p, 1.0)
}

/// The box of a label drawn `s` times larger than the zoom, in the picture's units.
fn scaled_box(w: f64, p: Point, s: f64) -> Rect {
    Rect {
        x: p.x - w * s / 2.0,
        y: p.y - LABEL_H * s / 2.0,
        w: w * s,
        h: LABEL_H * s,
    }
}

/// Whether `p` lies on the route's polyline.
fn on_route(route: &Route, p: Point) -> bool {
    route.table.windows(2).any(|w| {
        let (a, b) = (w[0].1, w[1].1);
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len2 = dx * dx + dy * dy;
        let s = if len2 > 0.0 {
            (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p.x - (a.x + dx * s)).hypot(p.y - (a.y + dy * s)) < 1e-6
    })
}

/// The boxes of part `i`'s labels at 100 %, at their `of_part` places.
fn part_boxes(l: &ArchLayout, i: usize) -> Vec<(String, Rect)> {
    part_boxes_at(l, i, 1.0)
}

/// The boxes of part `i`'s labels drawn `s` times larger than the zoom.
fn part_boxes_at(l: &ArchLayout, i: usize, s: f64) -> Vec<(String, Rect)> {
    l.edges_of[i]
        .iter()
        .zip(&l.labels.of_part[i])
        .filter(|(k, _)| l.edges[**k].label_w > 0.0)
        .map(|(k, f)| {
            let e = &l.edges[*k];
            (
                label_text(e),
                scaled_box(e.label_w, point_at(&e.route, *f), s),
            )
        })
        .collect()
}

fn assert_apart(boxes: &[(String, Rect)], what: &str) {
    for (i, (ta, a)) in boxes.iter().enumerate() {
        for (tb, b) in boxes.iter().skip(i + 1) {
            assert!(
                !a.overlaps(b),
                "{what}: \"{ta}\" {a:?} and \"{tb}\" {b:?} overlap"
            );
        }
    }
}

#[test]
fn the_labels_of_every_part_of_the_demo_lie_apart() {
    let (_, l) = since_containers();
    let api = l.nodes.iter().position(|n| n.title == "api").unwrap();
    let labelled = l.edges_of[api]
        .iter()
        .filter(|k| l.edges[**k].label_w > 0.0)
        .count();
    assert_eq!(labelled, 9, "the api's nine labelled links");
    for i in 0..l.nodes.len() {
        assert_apart(&part_boxes(&l, i), &l.nodes[i].title);
        // As large as the default window's fit draws them, too.
        let fitted = part_boxes_at(&l, i, label_scale(0.64));
        assert_apart(&fitted, &format!("{} at 64 %", l.nodes[i].title));
    }
    // Without a baseline too.
    let l = arch_layout(
        &demo_model(),
        None,
        Diagram::Containers,
        &LayoutOptions::default(),
    );
    for i in 0..l.nodes.len() {
        assert_apart(&part_boxes(&l, i), &l.nodes[i].title);
    }
}

/// One web app, one API to pass, six databases: the six links run through the same gap of the
/// APIs' lane.
fn fan() -> ArchModel {
    model(|m| {
        m.containers = vec![
            ctr("web", ContainerKind::WebApp),
            ctr("api", ContainerKind::Api),
        ];
        for i in 0..6 {
            m.containers
                .push(ctr(&format!("db{i}"), ContainerKind::Database));
        }
        let web = m.containers[0].id.clone();
        m.relations = (0..6)
            .map(|i| {
                let to = m.containers[2 + i].id.clone();
                rel(&web, &to, RelationKind::ReadsWrites, &format!("reads {i}"))
            })
            .collect();
    })
}

#[test]
fn six_links_through_one_gap_get_six_boxes_apart() {
    let l = arch_layout(&fan(), None, Diagram::Containers, &LayoutOptions::default());
    assert_eq!(l.edges.len(), 6);
    assert_eq!(
        l.lanes.len(),
        3,
        "a lane to pass between the web app and the databases"
    );
    let web = l.nodes.iter().position(|n| n.title == "web").unwrap();
    let boxes = part_boxes(&l, web);
    assert_eq!(boxes.len(), 6);
    assert_apart(&boxes, "web");
    // Placed all together, the same.
    let all: Vec<(String, Rect)> = l
        .edges
        .iter()
        .zip(&l.labels.all)
        .map(|(e, f)| (label_text(e), label_box(e.label_w, point_at(&e.route, *f))))
        .collect();
    assert_apart(&all, "all");
}

#[test]
fn every_place_is_one_of_the_fractions_and_the_same_input_gives_the_same() {
    let (_, l) = since_containers();
    let places = l.labels.all.iter().chain(l.labels.of_part.iter().flatten());
    for f in places {
        assert!(FRACTIONS.contains(f), "{f}");
    }
    let (_, again) = since_containers();
    assert_eq!(l.labels, again.labels);
    assert_eq!(l.labels.all.len(), l.edges.len());
    assert_eq!(l.labels.of_part.len(), l.nodes.len());
    for (i, links) in l.edges_of.iter().enumerate() {
        assert_eq!(l.labels.of_part[i].len(), links.len());
        assert_eq!(place(&l, links), l.labels.of_part[i]);
    }
}

#[test]
fn a_link_with_neither_label_nor_status_stands_at_the_middle() {
    let (_, mut l) = since_containers();
    for e in &mut l.edges {
        e.label = String::new();
        e.label_w = 0.0;
        e.status = None;
    }
    let every: Vec<usize> = (0..l.edges.len()).collect();
    assert!(place(&l, &every).iter().all(|f| (f - 0.5).abs() < 1e-12));
}

#[test]
fn a_labels_width_counts_its_prefix() {
    let (_, l) = since_containers();
    let new = l
        .edges
        .iter()
        .find(|e| e.status == Some(Status::New) && !e.label.is_empty())
        .expect("a new link with a label");
    let text = label_text(new);
    assert_eq!(text, format!("+ {}", new.label));
    assert!((new.label_w - label_width(&text)).abs() < 1e-9);
    // Each character by its kind: the prefix's "+" is wide and its space narrow.
    let by_kind: f64 = text
        .chars()
        .map(|c| match c {
            '+' | '≈' | '−' | '~' | 'm' | 'w' | '@' | '%' | '&' | '→' => LABEL_CHAR_WIDE,
            c if c.is_ascii_digit() || (c.is_ascii_uppercase() && c != 'I') => LABEL_CHAR_WIDE,
            'i' | 'j' | 'l' | 't' | 'f' | 'r' | 'I' | ' ' | '.' | ',' | ':' | ';' | '\'' | '!'
            | '|' | '/' | '(' | ')' | '[' | ']' | '-' => LABEL_CHAR_NARROW,
            _ => LABEL_CHAR,
        })
        .sum();
    assert!((new.label_w - (LABEL_PAD + by_kind)).abs() < 1e-9);
    assert!(new.label_w > label_width(&new.label));
    let approx = l
        .edges
        .iter()
        .find(|e| e.approximate && e.status.is_none() && !e.label.is_empty())
        .expect("an approximate link");
    assert_eq!(label_text(approx), format!("≈ {}", approx.label));
    assert!(label_width("").abs() < f64::EPSILON);
}

#[test]
fn every_status_link_without_a_shown_label_has_one_mark_on_its_route_and_they_keep_clear() {
    let (mut v, l) = since_containers();
    let hl = Highlight::default();
    let marks = link_marks(&v, &l, &hl);
    let want: Vec<usize> = (0..l.edges.len())
        .filter(|k| l.edges[*k].status.is_some_and(|s| s != Status::Unchanged))
        .collect();
    assert!(want.len() >= 2, "the demo has new and removed links");
    assert_eq!(
        marks.iter().map(|m| m.edge).collect::<Vec<_>>(),
        want,
        "one mark per new, changed or removed link"
    );
    for m in &marks {
        assert_eq!(Some(m.status), l.edges[m.edge].status);
        assert!(on_route(&l.edges[m.edge].route, m.at), "{}", m.edge);
    }
    for (i, a) in marks.iter().enumerate() {
        for b in marks.iter().skip(i + 1) {
            assert!(
                (a.at.x - b.at.x).abs() >= MARK_ROOM || (a.at.y - b.at.y).abs() >= MARK_ROOM,
                "marks of {} and {} at {:?} and {:?}",
                a.edge,
                b.edge,
                a.at,
                b.at
            );
        }
    }
    // A shown label carries the status: its link has no mark.
    let worker = l.nodes.iter().position(|n| n.title == "worker").unwrap();
    v.hover.clone_from(&l.nodes[worker].id);
    let hl = highlight(&v, &l);
    let lit_new: Vec<usize> = want
        .iter()
        .copied()
        .filter(|k| hl.lit_edges.contains(k) && !l.edges[*k].label.is_empty())
        .collect();
    assert!(!lit_new.is_empty());
    let marks = link_marks(&v, &l, &hl);
    for k in &lit_new {
        assert!(marks.iter().all(|m| m.edge != *k), "{k}");
    }
    assert_eq!(marks.len(), want.len() - lit_new.len());
}

#[test]
fn a_dot_inside_a_shown_label_is_not_returned_and_comes_back_when_the_label_hides() {
    let (mut v, l) = since_containers();
    let api = l.nodes.iter().position(|n| n.title == "api").unwrap();
    v.hover.clone_from(&l.nodes[api].id);
    let hl = highlight(&v, &l);
    let boxes = shown_label_boxes(&v, &l, &hl, 1.0);
    assert_eq!(boxes.len(), 9);
    // A dot exactly at a label's point, on a lit link.
    let k = *hl.lit_edges.iter().next().unwrap();
    let at = label_point(&v, &l, &hl, k);
    let dot = FlowMark {
        edge: k,
        at,
        radius: 2.8,
        opacity: 1.0,
        tone: None,
        status: None,
    };
    assert!(outside_labels(vec![dot.clone()], &boxes).is_empty());
    // The boxes grow with the label below 86 %.
    let small = shown_label_boxes(&v, &l, &hl, 0.64);
    assert!(small[0].w > boxes[0].w * 1.3);
    // No dot the view would paint lies in a shown label.
    for t in (0..3_600).step_by(37) {
        for m in outside_labels(flow_marks(&l, &hl, 1.0, i64::from(t)), &boxes) {
            assert!(boxes.iter().all(|b| !b.contains(m.at)));
        }
    }
    // Nothing highlighted: no label shows and the dot comes back.
    v.hover = None;
    let hl = highlight(&v, &l);
    let none = shown_label_boxes(&v, &l, &hl, 1.0);
    assert!(none.is_empty());
    assert_eq!(outside_labels(vec![dot.clone()], &none), vec![dot]);
}

#[test]
fn a_label_is_drawn_larger_than_the_zoom_only_below_86_percent() {
    assert!((label_scale(1.0) - 1.0).abs() < 1e-12);
    assert!((label_scale(2.0) - 1.0).abs() < 1e-12);
    // At the default window's fit the text is 9 px and LABEL_ROOM is that scale.
    let s = label_scale(0.64);
    assert!((LABEL_FONT * 0.64 * s - LABEL_MIN_FONT).abs() < 1e-9);
    assert!((s - LABEL_ROOM).abs() < 0.02, "{s}");
    assert!(label_scale(0.0).is_finite());
}

/// How far two rectangles reach into each other: the width and the height they share (0.0 for
/// a direction they do not share).
fn reach(a: &Rect, b: &Rect) -> (f64, f64) {
    let w = a.right().min(b.right()) - a.x.max(b.x);
    let h = a.bottom().min(b.bottom()) - a.y.max(b.y);
    (w.max(0.0), h.max(0.0))
}

/// The boxes [`place`] gives part `i`'s labelled links at its own places: `label_w` by
/// `LABEL_H`, both times `LABEL_ROOM`, centred on the point.
fn room_boxes(l: &ArchLayout, i: usize) -> Vec<(String, Rect)> {
    part_boxes_at(l, i, LABEL_ROOM)
}

#[test]
fn the_queues_two_labels_lie_off_every_card_every_badge_and_each_other() {
    let (_, l) = since_containers();
    let queue = l.nodes.iter().position(|n| n.title == "RabbitMQ").unwrap();
    let boxes = room_boxes(&l, queue);
    assert_eq!(boxes.len(), 2, "the queue's two labelled links");
    let field = Field::of(&l);
    for (text, b) in &boxes {
        for (n, c) in l.nodes.iter().zip(&field.cards) {
            assert!(
                shared(b, c) < 1e-9,
                "\"{text}\" {b:?} lies on {} {c:?}",
                n.title
            );
        }
        for s in &field.badges {
            assert!(
                shared(b, s) < 1e-9,
                "\"{text}\" {b:?} lies on a badge {s:?}"
            );
        }
    }
    assert!(shared(&boxes[0].1, &boxes[1].1) < 1e-9, "{boxes:?}");
}

#[test]
fn no_part_of_the_demo_has_a_label_of_its_own_on_its_name() {
    let (_, l) = since_containers();
    for (i, n) in l.nodes.iter().enumerate() {
        let Some(zone) = name_zone(&n.rect) else {
            continue;
        };
        for (text, b) in room_boxes(&l, i) {
            let (w, h) = reach(&b, &zone);
            assert!(
                w <= 1.0 || h <= 1.0,
                "{}: \"{text}\" {b:?} reaches {w:.1} by {h:.1} into its name {zone:?}",
                n.title
            );
        }
    }
}

#[test]
fn a_cards_name_zone_leaves_its_sides_and_its_bottom_rows() {
    let near = |a: Rect, b: Rect| {
        (a.x - b.x).abs() < 1e-9
            && (a.y - b.y).abs() < 1e-9
            && (a.w - b.w).abs() < 1e-9
            && (a.h - b.h).abs() < 1e-9
    };
    let card = Rect {
        x: 100.0,
        y: 40.0,
        w: CARD_W,
        h: CARD_H,
    };
    let zone = name_zone(&card).expect("a card has a name");
    assert!(near(
        zone,
        Rect {
            x: 100.0 + NAME_EDGE,
            y: 40.0,
            w: CARD_W - 2.0 * NAME_EDGE,
            h: CARD_H / 2.0 + CARD_NAME_ROW / 2.0,
        }
    ));
    assert!((zone.bottom() - 83.0).abs() < 1e-9, "{zone:?}");
    let component = Rect {
        x: 0.0,
        y: 0.0,
        w: COMPONENT_W,
        h: COMPONENT_H,
    };
    let zone = name_zone(&component).expect("a component has a name");
    assert!(near(
        zone,
        Rect {
            x: 32.0,
            y: 0.0,
            w: 140.0,
            h: 35.0,
        }
    ));
    let narrow = Rect {
        w: 60.0,
        ..component
    };
    assert_eq!(name_zone(&narrow), None);
}

/// A part drawn at `rect`, with `status`.
fn card(key: &str, rect: Rect, status: Option<Status>) -> ArchNode {
    ArchNode {
        id: ElementId::parse(&format!("ctr:svc/{key}#{key}")),
        key: key.to_owned(),
        kind: None,
        tone: Tone::Service,
        icon: "widgets",
        shape: Shape::Part,
        title: key.to_owned(),
        card_title: key.to_owned(),
        kind_line: String::new(),
        path: None,
        extra: Vec::new(),
        status,
        age: None,
        confidence: Confidence::Exact,
        origin: Origin::Detected,
        dimmed: false,
        holds: 0,
        lane: 0,
        rect,
        name: key.to_owned(),
        description: String::new(),
    }
}

#[test]
fn a_badge_costs_only_over_the_right_end_of_its_card() {
    let rect = Rect {
        x: 0.0,
        y: 100.0,
        w: CARD_W,
        h: CARD_H,
    };
    let layout = ArchLayout {
        nodes: vec![card("redis", rect, Some(Status::Changed))],
        ..ArchLayout::default()
    };
    let field = Field::of(&layout);
    // Above the card's left part, out of the badge's reach: nothing.
    let left = Rect {
        x: 0.0,
        y: rect.y - BADGE_RISE,
        w: CARD_W - BADGE_REACH,
        h: BADGE_RISE,
    };
    assert!(field.cost(&left).abs() < 1e-9, "{}", field.cost(&left));
    // Above its right end: NAME_WEIGHT times the strip it covers.
    let right = Rect {
        x: rect.right() - 60.0,
        y: rect.y - BADGE_RISE - 10.0,
        w: 50.0,
        h: 16.0,
    };
    let want = NAME_WEIGHT * 50.0 * 6.0;
    assert!(
        (field.cost(&right) - want).abs() < 1e-9,
        "{}",
        field.cost(&right)
    );
    // An unchanged card has no badge.
    let plain = Field::of(&ArchLayout {
        nodes: vec![card("redis", rect, None)],
        ..ArchLayout::default()
    });
    assert!(plain.cost(&right).abs() < 1e-9);
    // A card narrower than BADGE_REACH counts its whole width.
    let narrow = Rect { w: 80.0, ..rect };
    assert!((badge_strip(&narrow).x - narrow.x).abs() < 1e-9);
}

/// A straight route from `a` to `b`.
fn line(a: Point, b: Point) -> Route {
    let length = (b.x - a.x).hypot(b.y - a.y);
    Route {
        path: vec![PathCommand::MoveTo(a), PathCommand::LineTo(b)],
        arrow: [b, b, b],
        mid: Point {
            x: f64::midpoint(a.x, b.x),
            y: f64::midpoint(a.y, b.y),
        },
        length,
        table: vec![(0.0, a), (length, b)],
    }
}

/// A link along `route` whose box is `box_w` wide (its `label_w` times `LABEL_ROOM`).
fn link(key: &str, route: Route, box_w: f64) -> ArchEdge {
    ArchEdge {
        from: 0,
        to: 0,
        key: key.to_owned(),
        label: key.to_owned(),
        approximate: false,
        status: None,
        relation: None,
        route,
        label_w: box_w / LABEL_ROOM,
    }
}

#[test]
fn the_cheaper_of_the_two_orders_is_kept() {
    let p = |x: f64, y: f64| Point { x, y };
    let card_at = |left: f64| Rect {
        x: left,
        y: 80.0,
        w: CARD_W,
        h: CARD_H,
    };
    // Two cards 90 apart. The wide link runs down through the gap, 1000 long: free wherever it
    // stands. The narrow one runs across the gap, 210 long: free only at its middle, where the
    // wide one's middle is too.
    let layout = ArchLayout {
        nodes: vec![
            card("left", card_at(55.0 - CARD_W), None),
            card("right", card_at(145.0), None),
        ],
        edges: vec![
            link("wide", line(p(100.0, -400.0), p(100.0, 600.0)), 86.4),
            link("narrow", line(p(-5.0, 100.0), p(205.0, 100.0)), 81.0),
        ],
        ..ArchLayout::default()
    };
    let field = Field::of(&layout);
    let links = [0, 1];
    let box_of = |k: usize, frac: f64| {
        let edge = &layout.edges[k];
        let at = point_at(&edge.route, frac);
        scaled_box(edge.label_w, at, LABEL_ROOM)
    };
    let item = |j: usize| Item {
        j,
        w: layout.edges[j].label_w * LABEL_ROOM,
        h: LABEL_H * LABEL_ROOM,
        room: layout.edges[j].route.length - layout.edges[j].label_w * LABEL_ROOM,
    };
    let mut visits = 0;
    // Widest first: the wide label takes the middle and the narrow one is left with a card.
    let (widest, widest_cost) = placed(&layout, &field, &links, &[item(0), item(1)], &mut visits);
    assert!((widest[0] - 0.5).abs() < 1e-12, "{widest:?}");
    assert!(field.cost(&box_of(1, widest[1])) > 0.0, "{widest:?}");
    // Least room first: both free.
    let (tightest, tightest_cost) =
        placed(&layout, &field, &links, &[item(1), item(0)], &mut visits);
    assert!((tightest[1] - 0.5).abs() < 1e-12, "{tightest:?}");
    for (k, f) in tightest.iter().enumerate() {
        assert!(field.cost(&box_of(k, *f)).abs() < 1e-9, "{k} at {f}");
    }
    assert!(!box_of(0, tightest[0]).overlaps(&box_of(1, tightest[1])));
    assert!(tightest_cost < widest_cost);
    assert_eq!(place(&layout, &links), tightest, "the cheaper places");
    // Each order counts one visit per candidate.
    let mut counted = 0;
    let _ = place_in(&layout, &field, &links, &mut counted);
    assert!(counted >= 2 * 2 * FRACTIONS.len(), "{counted}");
}

#[test]
fn on_a_tie_the_places_of_widest_first_are_kept() {
    let p = |x: f64, y: f64| Point { x, y };
    // Two labels as wide as each other cross at their middles; the vertical route is shorter,
    // so least room first takes it first. Either way one label moves off the middle by as much:
    // the same cost, and widest first (here the order of `links`) wins.
    let layout = ArchLayout {
        edges: vec![
            link("across", line(p(0.0, 0.0), p(1000.0, 0.0)), 81.0),
            link("down", line(p(500.0, -150.0), p(500.0, 150.0)), 81.0),
        ],
        ..ArchLayout::default()
    };
    let field = Field::of(&layout);
    let item = |j: usize| Item {
        j,
        w: 81.0,
        h: LABEL_H * LABEL_ROOM,
        room: layout.edges[j].route.length - 81.0,
    };
    let mut visits = 0;
    let (widest, a) = placed(&layout, &field, &[0, 1], &[item(0), item(1)], &mut visits);
    let (tightest, b) = placed(&layout, &field, &[0, 1], &[item(1), item(0)], &mut visits);
    assert_ne!(widest, tightest, "the two orders place them differently");
    assert!((a - b).abs() < 1e-12, "{a} and {b}");
    assert_eq!(place(&layout, &[0, 1]), widest);
    assert!((widest[0] - 0.5).abs() < 1e-12);
}

#[test]
fn a_label_counts_wide_narrow_and_other_characters_each_by_its_own_measure() {
    let one = |s: &str| label_width(s) - LABEL_PAD;
    assert!((one("W") - LABEL_CHAR_WIDE).abs() < 1e-9);
    assert!((one("7") - LABEL_CHAR_WIDE).abs() < 1e-9);
    assert!((one("≈") - LABEL_CHAR_WIDE).abs() < 1e-9);
    assert!((one("i") - LABEL_CHAR_NARROW).abs() < 1e-9);
    assert!((one("I") - LABEL_CHAR_NARROW).abs() < 1e-9);
    assert!((one(" ") - LABEL_CHAR_NARROW).abs() < 1e-9);
    assert!((one("e") - LABEL_CHAR).abs() < 1e-9);
    // "+ " and "≈ " count: a wide sign and a narrow space.
    let w = label_width("uploads");
    assert!((label_width("+ uploads") - w - LABEL_CHAR_WIDE - LABEL_CHAR_NARROW).abs() < 1e-9);
    assert!(
        (label_width("Wi e") - LABEL_PAD - LABEL_CHAR_WIDE - 2.0 * LABEL_CHAR_NARROW - LABEL_CHAR)
            .abs()
            < 1e-9
    );
}
