//! Where a link's label and its status mark stand: a part's own labels lie apart, the links that
//! share a run through a lane fan out, every place is one of the nine fractions, the same input
//! gives the same places, a label's width counts its prefix, the marks keep clear, and the dots
//! pass under the shown labels.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty or a non-empty list reads best as is_empty"
)]

use std::collections::BTreeMap;
use std::sync::Arc;

use super::*;
use crate::architecture::tests::{ctr, model, rel, view_of};
use crate::architecture::{
    ArchModel, ArchView, ContainerKind, Diagram, FlowMark, Highlight, LABEL_CHAR, LABEL_FONT,
    LABEL_MIN_FONT, LABEL_PAD, LayoutOptions, RelationKind, Route, arch_layout, compare,
    demo_baseline, demo_model, flow_marks, highlight, label_point, label_scale, label_text,
    label_width, link_marks, outside_labels, shown_label_boxes,
};
use crate::graph::Point;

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
    let n = f64::from(u32::try_from(text.chars().count()).unwrap());
    assert!((new.label_w - (LABEL_PAD + LABEL_CHAR * n)).abs() < 1e-9);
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
