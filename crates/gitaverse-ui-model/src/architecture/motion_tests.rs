//! Motion: the easing, the frames of a transition, the pulse, the badge, the glide, the dots and
//! when they rest, the Motion chip, and the texts that say how the way of a call shows.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::collections::BTreeSet;
use std::sync::Arc;

use super::*;
use crate::architecture::tests::{ctr, model, rel, view_of};
use crate::architecture::{
    ArchEdge, ArchLane, ArchNode, ContainerKind, Diagram, ElementId, Highlight, LABELS_TOOLTIP,
    LINE_ARROW, LINE_DOT, LayoutOptions, LegendKey, LineSample, Origin, RelationKind, Shape,
    arch_layout, demo_model, highlight, legend,
};
use crate::architecture::{CARD_H, CARD_W, Confidence};

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-3
}

// ------------------------------------------------------------------ easing

#[test]
fn the_easings_run_from_0_to_1_and_clamp_outside() {
    assert!(close(ease_in_out_cubic(0.0), 0.0));
    assert!(close(ease_in_out_cubic(0.5), 0.5));
    assert!(close(ease_in_out_cubic(1.0), 1.0));
    assert!(close(ease_in_out_cubic(0.25), 4.0 * 0.25 * 0.25 * 0.25));
    assert!(close(ease_out_cubic(0.0), 0.0));
    assert!(close(ease_out_cubic(0.5), 0.875));
    assert!(close(ease_out_cubic(1.0), 1.0));
    for f in [ease_in_out_cubic, ease_out_cubic] {
        assert!(close(f(-0.5), 0.0));
        assert!(close(f(1.5), 1.0));
        assert!(close(f(f32::NAN), 0.0));
    }
}

// ------------------------------------------------------------------ the transition

const T: i64 = 5_000_000;

/// Two columns; `nodes` are (key, lane, y), `edges` (key, from, to).
fn lay(nodes: &[(&str, usize, f64)], edges: &[(&str, &str, &str)]) -> ArchLayout {
    let lane_x = |l: usize| 24.0 + (CARD_W + 64.0) * f64::from(u32::try_from(l).unwrap());
    let mut layout = ArchLayout {
        diagram: Diagram::Containers,
        orientation: Orientation::Columns,
        width: 600.0,
        height: 400.0,
        ..ArchLayout::default()
    };
    for l in 0..2 {
        layout.lanes.push(ArchLane {
            label: format!("lane {l}"),
            rect: Rect {
                x: lane_x(l),
                y: 24.0,
                w: CARD_W,
                h: 360.0,
            },
            nodes: Vec::new(),
        });
    }
    for (i, (key, lane, y)) in nodes.iter().enumerate() {
        layout.lanes[*lane].nodes.push(i);
        layout.nodes.push(ArchNode {
            id: ElementId::parse(&format!("ctr:svc/{key}#{key}")),
            key: (*key).to_owned(),
            kind: None,
            tone: Tone::Service,
            icon: "widgets",
            shape: Shape::Part,
            title: (*key).to_owned(),
            card_title: (*key).to_owned(),
            kind_line: String::new(),
            path: None,
            extra: Vec::new(),
            status: None,
            age: None,
            confidence: Confidence::Exact,
            origin: Origin::Detected,
            dimmed: false,
            holds: 0,
            lane: *lane,
            rect: Rect {
                x: lane_x(*lane),
                y: *y,
                w: CARD_W,
                h: CARD_H,
            },
            name: (*key).to_owned(),
            description: String::new(),
        });
    }
    let cards = layout.lane_cards();
    for (key, a, b) in edges {
        let (a, b) = (
            layout.node_by_key(a).unwrap(),
            layout.node_by_key(b).unwrap(),
        );
        let (na, nb) = (&layout.nodes[a], &layout.nodes[b]);
        let r = route(
            na.rect,
            nb.rect,
            na.lane,
            nb.lane,
            &cards,
            layout.orientation,
        );
        layout.edges.push(ArchEdge {
            from: a,
            to: b,
            key: (*key).to_owned(),
            label: String::new(),
            approximate: false,
            status: None,
            relation: None,
            route: r,
            label_w: 0.0,
        });
    }
    layout
}

/// One part leaves, one stays and moves up, one stays in place, one arrives; over 1,000 ms so
/// that the progress of a moment is exact.
fn sample() -> ArchTransition {
    let from = lay(
        &[("leave", 0, 76.0), ("move", 0, 172.0), ("still", 1, 76.0)],
        &[
            ("move-still", "move", "still"),
            ("leave-still", "leave", "still"),
        ],
    );
    let to = lay(
        &[("move", 0, 76.0), ("still", 1, 76.0), ("arrive", 1, 172.0)],
        &[
            ("move-still", "move", "still"),
            ("still-arrive", "still", "arrive"),
        ],
    );
    ArchTransition {
        id: 1,
        started_ms: T,
        duration_ms: 1_000,
        from: Arc::new(from),
        to: Arc::new(to),
        pulses: BTreeSet::new(),
    }
}

/// The frame's part drawing the node `key`.
fn node<'a>(t: &ArchTransition, f: &'a ArchFrame, key: &str) -> &'a NodeFrame {
    f.nodes
        .iter()
        .find(|n| match n.node {
            FrameRef::From(i) => t.from.nodes[i].key == key,
            FrameRef::To(i) => t.to.nodes[i].key == key,
        })
        .unwrap_or_else(|| panic!("no {key}"))
}

fn edge<'a>(t: &ArchTransition, f: &'a ArchFrame, key: &str) -> &'a EdgeFrame {
    f.edges
        .iter()
        .find(|e| match e.edge {
            FrameRef::From(i) => t.from.edges[i].key == key,
            FrameRef::To(i) => t.to.edges[i].key == key,
        })
        .unwrap_or_else(|| panic!("no {key}"))
}

/// The still frame of `layout`.
fn still_of(layout: &ArchLayout, side: fn(usize) -> FrameRef) -> (Vec<NodeFrame>, Vec<EdgeFrame>) {
    (
        layout
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| NodeFrame {
                node: side(i),
                rect: n.rect,
                opacity: 1.0,
            })
            .collect(),
        layout
            .edges
            .iter()
            .enumerate()
            .map(|(i, e)| EdgeFrame {
                edge: side(i),
                route: e.route.clone(),
                opacity: 1.0,
            })
            .collect(),
    )
}

#[test]
fn a_transition_fades_out_moves_and_fades_in_in_three_overlapping_phases() {
    let t = sample();
    let at = |p: i64| arch_frame(&t, T + p);
    let (leave_y, move_from, move_to, arrive_y) = (76.0, 172.0, 76.0, 172.0);

    // Progress 0: what was on screen; the arriving part is invisible, 10 px low.
    let f = at(0);
    assert!(close(f.progress, 0.0) && !f.done);
    assert!(close(node(&t, &f, "leave").opacity, 1.0));
    assert!(near(node(&t, &f, "leave").rect.y, leave_y));
    assert!(near(node(&t, &f, "move").rect.y, move_from));
    assert!(matches!(node(&t, &f, "move").node, FrameRef::To(_)));
    assert!(close(node(&t, &f, "arrive").opacity, 0.0));
    assert!(near(node(&t, &f, "arrive").rect.y, arrive_y + ARRIVE_RISE));

    // 0.16: the leaving part is half gone; the move has barely begun; nothing arrives yet.
    let f = at(160);
    assert!(close(f.progress, 0.16));
    assert!(close(node(&t, &f, "leave").opacity, 0.5));
    let moved = f64::from(ease_in_out_cubic(
        (0.16 - MOVE_START) / (MOVE_END - MOVE_START),
    ));
    assert!(near(
        node(&t, &f, "move").rect.y,
        move_from + (move_to - move_from) * moved
    ));
    assert!(node(&t, &f, "move").rect.y < move_from);
    assert!(close(node(&t, &f, "arrive").opacity, 0.0));
    assert!(close(edge(&t, &f, "leave-still").opacity, 0.5));
    assert!(close(edge(&t, &f, "still-arrive").opacity, 0.0));

    // 0.32: the leaving part and its link are gone.
    let f = at(320);
    assert!(close(node(&t, &f, "leave").opacity, 0.0));
    assert!(near(node(&t, &f, "leave").rect.y, leave_y));
    assert!(close(edge(&t, &f, "leave-still").opacity, 0.0));

    // 0.46: the moving part is half-way; the arriving part has started to rise.
    let f = at(460);
    assert!(near(
        node(&t, &f, "move").rect.y,
        f64::midpoint(move_from, move_to)
    ));
    let shown = ease_out_cubic((0.46 - ARRIVE_START) / (1.0 - ARRIVE_START));
    let arrive = node(&t, &f, "arrive");
    assert!(close(arrive.opacity, shown) && arrive.opacity > 0.0);
    assert!(near(
        arrive.rect.y,
        arrive_y + ARRIVE_RISE * f64::from(1.0 - shown)
    ));
    assert!(close(edge(&t, &f, "still-arrive").opacity, shown));

    // 0.82: the moving part is in place; the arriving one is nearly there.
    let f = at(820);
    assert!(near(node(&t, &f, "move").rect.y, move_to));
    let shown = ease_out_cubic((0.82 - ARRIVE_START) / (1.0 - ARRIVE_START));
    assert!(close(node(&t, &f, "arrive").opacity, shown));

    // The part in place stays in place, at full strength, all the way.
    for p in (0..=1_000).step_by(20) {
        let f = at(p);
        let s = node(&t, &f, "still");
        assert!(close(s.opacity, 1.0));
        assert!(near(s.rect.y, 76.0) && near(s.rect.x, t.to.nodes[1].rect.x));
    }

    // 1 and any later moment: the target exactly.
    let (nodes, edges) = still_of(&t.to, FrameRef::To);
    for p in [1_000, 1_001, 60_000] {
        let f = at(p);
        assert!(f.done);
        assert!(close(f.progress, 1.0));
        assert_eq!(f.nodes, nodes);
        assert_eq!(f.edges, edges);
    }
    // Before the start: the layout it leaves.
    let f = arch_frame(&t, T - 1);
    let (nodes, edges) = still_of(&t.from, FrameRef::From);
    assert!(!f.done);
    assert_eq!(f.nodes, nodes);
    assert_eq!(f.edges, edges);
}

#[test]
fn a_link_between_two_staying_parts_ends_on_both_rectangles_in_every_frame() {
    let t = sample();
    for p in (0..=1_000).step_by(10) {
        let f = arch_frame(&t, T + p);
        let link = edge(&t, &f, "move-still");
        assert!(close(link.opacity, 1.0));
        let src = node(&t, &f, "move").rect;
        let dst = node(&t, &f, "still").rect;
        let start = link.route.table.first().unwrap().1;
        let tip = link.route.arrow[0];
        assert!(near(start.x, src.right()), "{p}: {start:?} {src:?}");
        assert!(start.y >= src.y && start.y <= src.bottom(), "{p}");
        assert!(near(tip.x, dst.x), "{p}: {tip:?} {dst:?}");
        assert!(tip.y >= dst.y && tip.y <= dst.bottom(), "{p}");
    }
}

#[test]
fn the_first_layout_arrives_from_an_empty_one_and_the_move_takes_440_ms() {
    let to = sample().to;
    let t = ArchTransition {
        id: 2,
        started_ms: T,
        duration_ms: TRANSITION_MS,
        from: Arc::new(ArchLayout::default()),
        to: Arc::clone(&to),
        pulses: BTreeSet::new(),
    };
    let f = arch_frame(&t, T + 100);
    assert_eq!(f.nodes.len(), to.nodes.len());
    assert!(f.nodes.iter().all(|n| close(n.opacity, 0.0)));
    assert!(f.edges.iter().all(|e| close(e.opacity, 0.0)));
    assert!(!arch_frame(&t, T + 439).done);
    assert!(arch_frame(&t, T + 440).done);
    assert_eq!(t.lasts_ms(), TRANSITION_MS);
}

#[test]
fn the_new_badge_fades_in_over_200_ms() {
    let t = sample();
    assert!(close(badge_fade(&t, T - 50), 0.0));
    assert!(close(badge_fade(&t, T), 0.0));
    assert!(close(badge_fade(&t, T + 100), 0.5));
    assert!(close(badge_fade(&t, T + 200), 1.0));
    assert!(close(badge_fade(&t, T + 5_000), 1.0));
}

#[test]
fn a_pulse_rises_to_its_peak_and_settles_to_the_age_glow() {
    let mut t = sample();
    let rest = 0.2;
    // A part that does not pulse keeps its rest value at every moment.
    for ms in [-10, 0, 100, 315, 600, 900, 2_000] {
        assert!(close(pulse_glow(&t, "arrive", rest, T + ms), rest));
    }
    assert_eq!(t.lasts_ms(), 1_000);
    t.pulses.insert("arrive".to_owned());
    t.duration_ms = TRANSITION_MS;
    assert_eq!(t.lasts_ms(), PULSE_MS);
    let rise = i64::from(PULSE_MS) * 35 / 100;
    assert!(close(pulse_glow(&t, "arrive", rest, T - 1), rest));
    assert!(close(pulse_glow(&t, "arrive", rest, T), rest));
    // Linearly up: 100 ms in, 100/315 of the way.
    assert!(close(
        pulse_glow(&t, "arrive", rest, T + 100),
        rest + (PULSE_PEAK - rest) * (100.0 / 315.0)
    ));
    assert!(close(pulse_glow(&t, "arrive", rest, T + rise), PULSE_PEAK));
    for ms in [rise + 1, 500, 700, 850] {
        let g = pulse_glow(&t, "arrive", rest, T + ms);
        assert!(g > rest && g < PULSE_PEAK, "{ms}: {g}");
    }
    assert!(close(
        pulse_glow(&t, "arrive", rest, T + i64::from(PULSE_MS)),
        rest
    ));
    assert!(close(pulse_glow(&t, "arrive", rest, T + 5_000), rest));
    // Without an age the glow settles to nothing; other parts do not pulse.
    assert!(close(pulse_glow(&t, "arrive", 0.0, T + 2_000), 0.0));
    assert!(close(pulse_glow(&t, "still", 0.0, T + rise), 0.0));
}

// ------------------------------------------------------------------ the glide

#[test]
fn a_glide_eases_out_over_220_ms() {
    let from = Viewport {
        zoom: 1.0,
        x: 0.0,
        y: 0.0,
    };
    let to = Viewport {
        zoom: 2.0,
        x: -100.0,
        y: -50.0,
    };
    assert_eq!(glide_frame(from, to, T, T - 5), (from, false));
    assert_eq!(glide_frame(from, to, T, T), (from, false));
    let (mid, done) = glide_frame(from, to, T, T + 110);
    let e = ease_out_cubic(0.5);
    assert!(!done);
    assert!(near(mid.zoom, 1.0 + f64::from(e)));
    assert!(close(mid.x, -100.0 * e) && close(mid.y, -50.0 * e));
    assert_eq!(
        glide_frame(from, to, T, T + i64::from(GLIDE_MS)),
        (to, true)
    );
    assert_eq!(glide_frame(from, to, T, T + 9_000), (to, true));
}

#[test]
fn a_zoom_about_a_point_keeps_that_point_still_through_the_glide() {
    // The screen point (300, 200) shows the picture's point p at 100 %, offset 0.
    let (sx, sy) = (300.0_f64, 200.0_f64);
    let from = Viewport {
        zoom: 1.0,
        x: 0.0,
        y: 0.0,
    };
    let (px, py) = (sx - f64::from(from.x), sy - f64::from(from.y));
    // At 150 % the offsets that keep it there.
    let zoom = 1.5;
    let to = Viewport {
        zoom,
        x: narrow(sx - px * zoom),
        y: narrow(sy - py * zoom),
    };
    for ms in [0, 30, 60, 110, 180, 220] {
        let (v, _) = glide_frame(from, to, T, T + ms);
        let x = f64::from(v.x) + px * v.zoom;
        let y = f64::from(v.y) + py * v.zoom;
        assert!(
            (x - sx).abs() < 1e-2 && (y - sy).abs() < 1e-2,
            "{ms}: {x}, {y}"
        );
    }
}

// ------------------------------------------------------------------ the dots

fn containers() -> ArchLayout {
    arch_layout(
        &demo_model(),
        None,
        Diagram::Containers,
        &LayoutOptions::default(),
    )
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
        let (cx, cy) = (a.x + dx * s, a.y + dy * s);
        (p.x - cx).hypot(p.y - cy) < 1e-6
    })
}

#[test]
fn no_dots_at_level_zero() {
    let l = containers();
    assert!(flow_marks(&l, &Highlight::default(), 0.0, T).is_empty());
    assert!(!flow_running(&l, &Highlight::default(), 0.0));
}

#[test]
fn at_rest_every_link_carries_one_muted_dot_on_its_route() {
    let l = containers();
    assert!(l.edges.len() <= FLOW_MAX_LINKS && !l.edges.is_empty());
    let marks = flow_marks(&l, &Highlight::default(), 1.0, T);
    assert_eq!(marks.len(), l.edges.len());
    for (k, m) in marks.iter().enumerate() {
        assert_eq!(m.edge, k);
        assert_eq!(m.tone, None);
        assert!(close(m.radius, FLOW_CALM_RADIUS));
        assert!(m.opacity <= FLOW_CALM_OPACITY + 1e-6);
        assert!(on_route(&l.edges[k].route, m.at), "{k}");
    }
    assert!(flow_running(&l, &Highlight::default(), 1.0));
}

#[test]
fn a_lit_link_carries_two_dots_half_a_period_apart_in_the_tone_it_leaves() {
    let l = containers();
    let mut v = view_of(demo_model());
    v.layout = Some(Arc::new(l.clone()));
    let api = l
        .nodes
        .iter()
        .position(|n| n.title == "api")
        .expect("the api");
    v.hover.clone_from(&l.nodes[api].id);
    let hl = highlight(&v, &l);
    let marks = flow_marks(&l, &hl, 1.0, T);
    let later = flow_marks(&l, &hl, 1.0, T + i64::from(FLOW_LIT_MS) / 2);
    for k in 0..l.edges.len() {
        let of: Vec<&FlowMark> = marks.iter().filter(|m| m.edge == k).collect();
        if hl.lit_edges.contains(&k) {
            assert_eq!(of.len(), 2, "{k}");
            let from_tone = l.nodes[l.edges[k].from].tone;
            for m in &of {
                assert_eq!(m.tone, Some(from_tone));
                assert!(close(m.radius, FLOW_LIT_RADIUS));
                assert!(on_route(&l.edges[k].route, m.at));
            }
            // Half a period later the second dot is where the first was.
            let next: Vec<&FlowMark> = later.iter().filter(|m| m.edge == k).collect();
            assert!(near(next[0].at.x, of[1].at.x) && near(next[0].at.y, of[1].at.y));
        } else {
            // A link that steps back carries none.
            assert!(of.is_empty(), "{k}");
        }
    }
    assert!(flow_running(&l, &hl, 1.0));
}

#[test]
fn above_40_links_only_lit_links_carry_dots() {
    let m = model(|m| {
        m.containers = (0..12)
            .map(|i| ctr(&format!("svc{i:02}"), ContainerKind::Api))
            .collect();
        let ids: Vec<ElementId> = m.containers.iter().map(|c| c.id.clone()).collect();
        let mut rels = Vec::new();
        for (i, a) in ids.iter().enumerate() {
            for b in ids.iter().skip(i + 1) {
                rels.push(rel(a, b, RelationKind::Calls, "calls"));
            }
        }
        m.relations = rels;
    });
    let l = arch_layout(&m, None, Diagram::Containers, &LayoutOptions::default());
    assert!(l.edges.len() > FLOW_MAX_LINKS);
    assert!(flow_marks(&l, &Highlight::default(), 1.0, T).is_empty());
    assert!(!flow_running(&l, &Highlight::default(), 1.0));
    let mut v = view_of(m);
    v.layout = Some(Arc::new(l.clone()));
    v.hover.clone_from(&l.nodes[0].id);
    let hl = highlight(&v, &l);
    let marks = flow_marks(&l, &hl, 1.0, T);
    assert_eq!(marks.len(), 2 * hl.lit_edges.len());
    assert!(marks.iter().all(|m| hl.lit_edges.contains(&m.edge)));
    // Under a legend entry no link is lit, and the calm dots stay off above 40 links.
    v.hover = None;
    v.legend_hover = Some(LegendKey::Tone(Tone::Service));
    let hl = highlight(&v, &l);
    assert!(flow_marks(&l, &hl, 1.0, T).is_empty());
}

#[test]
fn a_dot_fades_in_and_out_at_the_ends_of_its_way_and_carries_the_level() {
    let mut l = containers();
    l.edges.truncate(1);
    let hl = Highlight::default();
    let period = i64::from(FLOW_CALM_MS);
    let marks: Vec<FlowMark> = (0..period)
        .map(|ms| flow_marks(&l, &hl, 1.0, T + ms).remove(0))
        .collect();
    let (lo, hi) = marks.iter().fold((f32::MAX, 0.0_f32), |(lo, hi), m| {
        (lo.min(m.opacity), hi.max(m.opacity))
    });
    assert!(lo < 0.01, "{lo}");
    assert!(close(hi, FLOW_CALM_OPACITY));
    // The faintest dot is at an end of the route.
    let faint = marks.iter().find(|m| close(m.opacity, lo)).unwrap();
    let route = &l.edges[0].route;
    let (start, end) = (
        route.table.first().unwrap().1,
        route.table.last().unwrap().1,
    );
    let d = |p: Point| (p.x - faint.at.x).hypot(p.y - faint.at.y);
    assert!(d(start).min(d(end)) < route.length * 0.01);
    // The level multiplies every opacity.
    let full = flow_marks(&l, &hl, 1.0, T + 1_234);
    let half = flow_marks(&l, &hl, 0.5, T + 1_234);
    assert!(close(half[0].opacity, full[0].opacity * 0.5));
    // An approximate link's dots keep 60 %.
    l.edges[0].approximate = true;
    let approx = flow_marks(&l, &hl, 1.0, T + 1_234);
    assert!(close(approx[0].opacity, full[0].opacity * FLOW_APPROXIMATE));
    // A removed link carries none.
    l.edges[0].status = Some(Status::Removed);
    assert!(flow_marks(&l, &hl, 1.0, T).is_empty());
}

#[test]
fn links_never_run_in_step_and_a_period_brings_every_dot_back() {
    let mut l = containers();
    // Two links on one route, with different keys.
    let route0 = l.edges[0].route.clone();
    l.edges[1].route = route0;
    let hl = Highlight::default();
    let marks = flow_marks(&l, &hl, 1.0, T);
    assert!(!(near(marks[0].at.x, marks[1].at.x) && near(marks[0].at.y, marks[1].at.y)));
    let l = containers();
    assert_eq!(
        flow_marks(&l, &hl, 1.0, T),
        flow_marks(&l, &hl, 1.0, T + i64::from(FLOW_CALM_MS))
    );
    let mut v = view_of(demo_model());
    v.layout = Some(Arc::new(l.clone()));
    v.hover.clone_from(&l.nodes[0].id);
    let lit = highlight(&v, &l);
    assert_eq!(
        flow_marks(&l, &lit, 1.0, T),
        flow_marks(&l, &lit, 1.0, T + i64::from(FLOW_LIT_MS))
    );
    // FNV-1a, as the spec names it.
    assert_eq!(fnv1a(b""), 0x811c_9dc5);
    assert_eq!(fnv1a(b"a"), 0xe40c_292c);
}

#[test]
fn the_dots_run_ten_seconds_after_the_last_touch_and_fade_over_the_last() {
    let state = AppState::start_screen();
    let mut v = view_of(demo_model());
    v.flow_since_ms = T;
    let at = |v: &ArchView, s: &AppState, ms: i64| flow_level(s, v, T + ms);
    assert!(close(at(&v, &state, 0), 1.0));
    assert!(close(at(&v, &state, 9_000), 1.0));
    assert!(close(at(&v, &state, 9_500), 0.5));
    assert!(close(at(&v, &state, 10_000), 0.0));
    assert!(close(at(&v, &state, 60_000), 0.0));
    // Off with the switch, with reduced motion, and while a transition moves the links.
    v.motion = false;
    assert!(close(at(&v, &state, 0), 0.0));
    v.motion = true;
    let mut reduced = state.clone();
    reduced.reduce_motion = true;
    assert!(close(at(&v, &reduced, 0), 0.0));
    v.transition = Some(Arc::new(sample()));
    assert!(close(at(&v, &state, 0), 0.0));
}

// ------------------------------------------------------------------ the switch and the texts

#[test]
fn the_motion_chip_is_off_and_disabled_with_reduced_motion() {
    let mut state = AppState::start_screen();
    let mut v = view_of(demo_model());
    assert!(motion_on(&state, &v));
    assert_eq!(
        motion_chip(&state, &v),
        MotionChip {
            on: true,
            enabled: true,
            tooltip: "Dots run along the links in the direction of each call",
        }
    );
    v.motion = false;
    assert!(!motion_on(&state, &v));
    assert_eq!(
        motion_chip(&state, &v),
        MotionChip {
            on: false,
            enabled: true,
            tooltip: MOTION_TOOLTIP,
        }
    );
    v.motion = true;
    state.reduce_motion = true;
    assert!(!motion_on(&state, &v));
    assert_eq!(
        motion_chip(&state, &v),
        MotionChip {
            on: false,
            enabled: false,
            tooltip: "Your system asks for reduced motion",
        }
    );
    assert_eq!(
        MOTION_REDUCED_TOOLTIP,
        "Your system asks for reduced motion"
    );
}

#[test]
fn the_labels_tooltip_and_the_legend_s_last_line_in_both_states() {
    assert_eq!(
        LABELS_TOOLTIP,
        "Show every link's label, not only those of the highlighted part"
    );
    let m = demo_model();
    let l = containers();
    let last = |motion: bool| {
        let lg = legend(&m, &l, motion);
        let e = lg.groups.last().unwrap().entries.last().unwrap().clone();
        (e.sample, e.label, e.name)
    };
    assert_eq!(
        last(true),
        (
            Some(LineSample::Dot),
            "a moving dot runs the way of the call".to_owned(),
            LINE_DOT.to_owned()
        )
    );
    assert_eq!(
        last(false),
        (
            Some(LineSample::Arrow),
            "the arrowhead points the way of the call".to_owned(),
            LINE_ARROW.to_owned()
        )
    );
}

#[test]
fn the_numbers_of_the_spec() {
    assert_eq!(
        [
            TRANSITION_MS,
            PULSE_MS,
            HIGHLIGHT_MS,
            GLIDE_MS,
            BADGE_MS,
            FLOW_CALM_MS,
            FLOW_LIT_MS,
            FLOW_FPS,
            FLOW_REST_MS,
            FLOW_REST_FADE_MS
        ],
        [440, 900, 140, 220, 200, 3_600, 1_800, 30, 10_000, 1_000]
    );
    for (a, b) in [
        (LEAVE_END, 0.32),
        (MOVE_START, 0.10),
        (MOVE_END, 0.82),
        (ARRIVE_START, 0.45),
        (PULSE_PEAK, 0.95),
        (PULSE_RISE, 0.35),
        (FLOW_FADE, 0.12),
    ] {
        assert!(close(a, b));
    }
    assert!(near(ARRIVE_RISE, 10.0));
    assert_eq!(FLOW_MAX_LINKS, 40);
}

// ------------------------------------------------------------------ labels in a transition

/// The demo's Containers moving from Since at Nothing to its baseline (`forward`), or back.
fn since_move(forward: bool) -> (ArchView, ArchTransition) {
    let shown = demo_model();
    let (d, merged) = crate::architecture::compare(
        &crate::architecture::demo_baseline(),
        &std::collections::BTreeMap::new(),
        &shown,
    );
    let plain = Arc::new(containers());
    let since = Arc::new(arch_layout(
        &merged,
        Some(&d),
        Diagram::Containers,
        &LayoutOptions::default(),
    ));
    let (from, to) = if forward {
        (plain, since)
    } else {
        (since, plain)
    };
    let mut v = view_of(shown);
    v.diagram = Diagram::Containers;
    v.layout = Some(Arc::clone(&to));
    let t = ArchTransition {
        id: 1,
        started_ms: T,
        duration_ms: 1_000,
        from,
        to,
        pulses: BTreeSet::new(),
    };
    (v, t)
}

#[test]
fn during_a_transition_a_label_and_a_mark_stand_on_that_frames_route_at_their_fraction() {
    for forward in [true, false] {
        let (mut v, tr) = since_move(forward);
        let t = &tr;
        let api = t.to.nodes.iter().position(|n| n.title == "api").unwrap();
        v.hover.clone_from(&t.to.nodes[api].id);
        let hl = highlight(&v, &t.to);
        let mut labels = 0;
        let mut marks = 0;
        for ms in [0, 150, 300, 500, 820, 999] {
            let frame = arch_frame(t, T + ms);
            for ef in &frame.edges {
                let FrameRef::To(k) = ef.edge else { continue };
                if !draws_label(&v, &t.to, &hl, k) {
                    continue;
                }
                let p = frame_label_point(&v, t, &hl, ef);
                assert!(on_route(&ef.route, p), "{ms}: {k}");
                let frac = label_frac(&v, &t.to, &hl, k);
                assert_eq!(p, point_at(&ef.route, frac));
                labels += 1;
            }
            for m in frame_link_marks(&v, t, &frame, &hl) {
                let ef = &frame.edges[m.edge];
                assert!(on_route(&ef.route, m.at), "{ms}: mark {}", m.edge);
                marks += 1;
            }
        }
        assert!(
            labels > 0 && marks > 0,
            "{forward}: {labels} labels, {marks} marks"
        );
        // At its end a frame's places are the layout's: nothing jumps.
        let end = arch_frame(t, T + 1_000);
        for ef in &end.edges {
            let FrameRef::To(k) = ef.edge else { continue };
            assert_eq!(
                frame_label_point(&v, t, &hl, ef),
                crate::architecture::label_point(&v, &t.to, &hl, k)
            );
        }
        let at_end: Vec<(Point, Status)> = frame_link_marks(&v, t, &end, &hl)
            .iter()
            .map(|m| (m.at, m.status))
            .collect();
        let still: Vec<(Point, Status)> = crate::architecture::link_marks(&v, &t.to, &hl)
            .iter()
            .map(|m| (m.at, m.status))
            .collect();
        assert_eq!(at_end, still);
    }
}
