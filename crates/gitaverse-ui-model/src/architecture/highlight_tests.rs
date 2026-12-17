//! The highlight: what a hover, a legend entry, the keyboard's part and the selection light, in
//! which order, the strengths and labels that follow, the level of detail, the fade of a
//! change of highlight, and the quiet lines of a busy picture.

use std::collections::BTreeSet;
use std::sync::Arc;

use proptest::prelude::*;

use super::*;
use crate::architecture::tests::{ctr, model, rel, view_of};
use crate::architecture::{
    ArchModel, ContainerKind, Diagram, HIGHLIGHT_MS, LayoutOptions, RelationKind, Tone,
    arch_layout, demo_model, ease_out_cubic,
};

/// web → api → db, worker → db, api → admin.
fn mini() -> ArchModel {
    model(|m| {
        m.containers = vec![
            ctr("web", ContainerKind::WebApp),
            ctr("api", ContainerKind::Api),
            ctr("db", ContainerKind::Database),
            ctr("worker", ContainerKind::Worker),
            ctr("admin", ContainerKind::Api),
        ];
        let id = |n: &str| {
            m.containers
                .iter()
                .find(|c| c.name.as_ref() == n)
                .unwrap()
                .id
                .clone()
        };
        m.relations = vec![
            rel(&id("web"), &id("api"), RelationKind::Calls, "HTTPS/JSON"),
            rel(&id("api"), &id("db"), RelationKind::ReadsWrites, "SQL"),
            rel(&id("worker"), &id("db"), RelationKind::ReadsWrites, "SQL"),
            rel(&id("api"), &id("admin"), RelationKind::Calls, "calls"),
        ];
    })
}

/// A view of `m` showing `diagram`, laid out.
fn laid(m: ArchModel, diagram: Diagram) -> ArchView {
    let layout = arch_layout(&m, None, diagram, &LayoutOptions::default());
    let mut v = view_of(m);
    v.diagram = diagram;
    v.layout = Some(Arc::new(layout));
    v
}

fn layout(v: &ArchView) -> Arc<ArchLayout> {
    Arc::clone(v.layout.as_ref().unwrap())
}

/// The element id of the part named `name`.
fn part(v: &ArchView, name: &str) -> ElementId {
    let l = layout(v);
    l.nodes
        .iter()
        .find(|n| n.title == name)
        .and_then(|n| n.id.clone())
        .unwrap_or_else(|| panic!("no part {name}"))
}

/// The index of the part named `name`.
fn ix(v: &ArchView, name: &str) -> usize {
    layout(v).node_of(&part(v, name)).unwrap()
}

/// The index of the link from `a` to `b`.
fn link(v: &ArchView, a: &str, b: &str) -> usize {
    let (a, b) = (ix(v, a), ix(v, b));
    layout(v)
        .edges
        .iter()
        .position(|e| e.from == a && e.to == b)
        .unwrap()
}

fn set(items: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
    items.into_iter().collect()
}

/// The neighbourhood of `i` read from the links themselves.
fn brute(l: &ArchLayout, i: usize) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let mut nodes = set([i]);
    let mut edges = BTreeSet::new();
    for (k, e) in l.edges.iter().enumerate() {
        if e.from == i || e.to == i {
            nodes.insert(e.from);
            nodes.insert(e.to);
            edges.insert(k);
        }
    }
    (nodes, edges)
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

// ------------------------------------------------------------------ what lights

#[test]
fn hovering_a_part_lights_it_its_neighbours_both_ways_and_the_links_between() {
    let mut v = laid(mini(), Diagram::Containers);
    v.hover = Some(part(&v, "api"));
    let l = layout(&v);
    let hl = highlight(&v, &l);
    assert_eq!(hl.source, HighlightSource::Hover);
    assert_eq!(
        hl.lit_nodes,
        set([ix(&v, "web"), ix(&v, "api"), ix(&v, "db"), ix(&v, "admin")])
    );
    assert_eq!(
        hl.lit_edges,
        set([
            link(&v, "web", "api"),
            link(&v, "api", "db"),
            link(&v, "api", "admin")
        ])
    );
    // The strengths of every part and link.
    for (i, n) in l.nodes.iter().enumerate() {
        let want = if n.title == "worker" {
            Strength::Stepped
        } else {
            Strength::Lit
        };
        assert_eq!(node_strength(&hl, i), want, "{}", n.title);
    }
    for k in 0..l.edges.len() {
        let want = if k == link(&v, "worker", "db") {
            Strength::Stepped
        } else {
            Strength::Lit
        };
        assert_eq!(edge_strength(&hl, &l, k), want);
    }

    // The demo's Containers, every part against a brute-force reading of the links.
    let mut d = laid(demo_model(), Diagram::Containers);
    let dl = layout(&d);
    for (i, n) in dl.nodes.iter().enumerate() {
        d.hover.clone_from(&n.id);
        let hl = highlight(&d, &dl);
        let (nodes, edges) = brute(&dl, i);
        assert_eq!(hl.lit_nodes, nodes, "{}", n.key);
        assert_eq!(hl.lit_edges, edges, "{}", n.key);
        for k in 0..dl.edges.len() {
            let lit = edges.contains(&k);
            assert_eq!(
                edge_strength(&hl, &dl, k),
                if lit {
                    Strength::Lit
                } else {
                    Strength::Stepped
                }
            );
        }
    }
}

#[test]
fn without_a_highlight_everything_is_at_rest() {
    let v = laid(mini(), Diagram::Containers);
    let l = layout(&v);
    let hl = highlight(&v, &l);
    assert_eq!(hl, Highlight::default());
    assert!((0..l.nodes.len()).all(|i| node_strength(&hl, i) == Strength::Normal));
    assert!((0..l.edges.len()).all(|k| edge_strength(&hl, &l, k) == Strength::Normal));
}

#[test]
fn a_legend_kind_lights_the_parts_of_its_tone_and_no_link() {
    let mut v = laid(mini(), Diagram::Containers);
    v.legend_hover = Some(LegendKey::Tone(Tone::Service));
    let l = layout(&v);
    let hl = highlight(&v, &l);
    assert_eq!(hl.source, HighlightSource::Legend);
    assert_eq!(hl.lit_nodes, set([ix(&v, "api"), ix(&v, "admin")]));
    assert!(hl.lit_edges.is_empty());
    assert_eq!(node_strength(&hl, ix(&v, "api")), Strength::Lit);
    assert_eq!(node_strength(&hl, ix(&v, "web")), Strength::Stepped);
    // A link between two lit parts stays at rest; the others step back.
    assert_eq!(
        edge_strength(&hl, &l, link(&v, "api", "admin")),
        Strength::Normal
    );
    for (a, b) in [("web", "api"), ("api", "db"), ("worker", "db")] {
        assert_eq!(
            edge_strength(&hl, &l, link(&v, a, b)),
            Strength::Stepped,
            "{a} → {b}"
        );
    }
    // On the demo's Containers: the two external systems.
    let mut d = laid(demo_model(), Diagram::Containers);
    d.legend_hover = Some(LegendKey::Tone(Tone::External));
    let dl = layout(&d);
    let hl = highlight(&d, &dl);
    let externals: BTreeSet<usize> = dl
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.tone == Tone::External)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(externals.len(), 2);
    assert_eq!(hl.lit_nodes, externals);
    assert!(hl.lit_edges.is_empty());
    // An entry that stands for no drawn part gives way.
    v.legend_hover = Some(LegendKey::Tone(Tone::Pipeline));
    assert_eq!(highlight(&v, &l).source, HighlightSource::None);
}

#[test]
fn a_selected_relation_lights_its_link_and_its_two_ends() {
    let mut v = laid(mini(), Diagram::Containers);
    let l = layout(&v);
    let k = link(&v, "worker", "db");
    v.selection.clone_from(&l.edges[k].relation);
    let hl = highlight(&v, &l);
    assert_eq!(hl.source, HighlightSource::Selection);
    assert_eq!(hl.lit_nodes, set([ix(&v, "worker"), ix(&v, "db")]));
    assert_eq!(hl.lit_edges, set([k]));
    assert_eq!(edge_strength(&hl, &l, k), Strength::Lit);
    assert_eq!(
        edge_strength(&hl, &l, link(&v, "api", "db")),
        Strength::Stepped
    );
    assert_eq!(node_strength(&hl, ix(&v, "worker")), Strength::Lit);
    assert_eq!(node_strength(&hl, ix(&v, "api")), Strength::Stepped);
    // A relation row of Details under the pointer does the same.
    v.selection = None;
    v.hover.clone_from(&l.edges[k].relation);
    let hovered = highlight(&v, &l);
    assert_eq!(hovered.source, HighlightSource::Hover);
    assert_eq!(hovered.lit_edges, set([k]));
}

#[test]
fn what_is_pointed_at_wins_then_the_legend_then_the_focused_cursor_then_the_selection() {
    let mut v = laid(mini(), Diagram::Containers);
    let l = layout(&v);
    v.selection = Some(part(&v, "worker"));
    let hl = highlight(&v, &l);
    assert_eq!(hl.source, HighlightSource::Selection);
    assert_eq!(hl.lit_nodes, set([ix(&v, "worker"), ix(&v, "db")]));
    // The cursor counts only while the canvas has the focus.
    v.cursor = Some(part(&v, "admin"));
    assert_eq!(highlight(&v, &l).source, HighlightSource::Selection);
    v.canvas_focus = true;
    let hl = highlight(&v, &l);
    assert_eq!(hl.source, HighlightSource::Cursor);
    assert_eq!(hl.lit_nodes, set([ix(&v, "admin"), ix(&v, "api")]));
    // A legend entry shows while a part is selected and the keyboard rests on another.
    v.legend_hover = Some(LegendKey::Tone(Tone::Database));
    let hl = highlight(&v, &l);
    assert_eq!(hl.source, HighlightSource::Legend);
    assert_eq!(hl.lit_nodes, set([ix(&v, "db")]));
    // What the pointer is on beats them all.
    v.hover = Some(part(&v, "web"));
    let hl = highlight(&v, &l);
    assert_eq!(hl.source, HighlightSource::Hover);
    assert_eq!(hl.lit_nodes, set([ix(&v, "web"), ix(&v, "api")]));
    // A part that is not drawn here gives way to the next source.
    v.hover = Some(ElementId::parse("ctr:svc/gone#gone").unwrap());
    assert_eq!(highlight(&v, &l).source, HighlightSource::Legend);
}

#[test]
fn the_centre_is_the_hovered_the_keyboards_or_the_selected_part_and_none_otherwise() {
    let mut v = laid(mini(), Diagram::Containers);
    let l = layout(&v);
    assert_eq!(highlight(&v, &l).centre, None);
    v.selection = Some(part(&v, "worker"));
    assert_eq!(highlight(&v, &l).centre, Some(ix(&v, "worker")));
    v.cursor = Some(part(&v, "admin"));
    v.canvas_focus = true;
    assert_eq!(highlight(&v, &l).centre, Some(ix(&v, "admin")));
    v.hover = Some(part(&v, "web"));
    assert_eq!(highlight(&v, &l).centre, Some(ix(&v, "web")));
    // A relation, a legend entry and the status filter have no centre.
    v.hover.clone_from(&l.edges[link(&v, "api", "db")].relation);
    let hl = highlight(&v, &l);
    assert_eq!(hl.source, HighlightSource::Hover);
    assert_eq!(hl.centre, None);
    v.hover = None;
    v.legend_hover = Some(LegendKey::Tone(Tone::Database));
    let hl = highlight(&v, &l);
    assert_eq!(hl.source, HighlightSource::Legend);
    assert_eq!(hl.centre, None);
    let (filtered, fl) = filtered_view();
    let hl = highlight(&filtered, &fl);
    assert_eq!(hl.source, HighlightSource::Filter);
    assert_eq!(hl.centre, None);
}

/// The demo's Containers with its baseline and the New chip pressed.
fn filtered_view() -> (ArchView, Arc<ArchLayout>) {
    let shown = demo_model();
    let (d, merged) = crate::architecture::compare(
        &crate::architecture::demo_baseline(),
        &std::collections::BTreeMap::new(),
        &shown,
    );
    let l = Arc::new(arch_layout(
        &merged,
        Some(&d),
        Diagram::Containers,
        &LayoutOptions::default(),
    ));
    let mut v = view_of(shown);
    v.diff = Some(Arc::new(d));
    v.merged = Some(Arc::new(merged));
    v.diagram = Diagram::Containers;
    v.layout = Some(Arc::clone(&l));
    v.status_filter = crate::architecture::StatusFilter::New;
    (v, l)
}

#[test]
fn a_label_stands_at_its_parts_place_while_the_part_is_lit_and_at_the_common_one_else() {
    let mut v = view_of(demo_model());
    let l = arch_layout(
        &demo_model(),
        None,
        Diagram::Containers,
        &LayoutOptions::default(),
    );
    v.diagram = Diagram::Containers;
    v.layout = Some(Arc::new(l.clone()));
    let api = l.nodes.iter().position(|n| n.title == "api").unwrap();
    v.hover.clone_from(&l.nodes[api].id);
    let hl = highlight(&v, &l);
    for (j, k) in l.edges_of[api].iter().enumerate() {
        let f = l.labels.of_part[api][j];
        assert!((label_frac(&v, &l, &hl, *k) - f).abs() < 1e-12);
        assert_eq!(
            label_point(&v, &l, &hl, *k),
            point_at(&l.edges[*k].route, f)
        );
    }
    // With Labels on every label stands at the common place.
    v.labels_always = true;
    for k in 0..l.edges.len() {
        assert!((label_frac(&v, &l, &hl, k) - l.labels.all[k]).abs() < 1e-12);
    }
    // Without a centre too.
    v.labels_always = false;
    for k in 0..l.edges.len() {
        assert!((label_frac(&v, &l, &Highlight::default(), k) - l.labels.all[k]).abs() < 1e-12);
    }
}

#[test]
fn labels_show_on_lit_links_or_everywhere_with_labels_on() {
    let mut v = laid(mini(), Diagram::Containers);
    let l = layout(&v);
    v.hover = Some(part(&v, "worker"));
    let hl = highlight(&v, &l);
    let lit = link(&v, "worker", "db");
    let other = link(&v, "web", "api");
    assert!(label_shown(&v, &hl, lit));
    assert!(!label_shown(&v, &hl, other));
    assert!(!label_shown(&v, &Highlight::default(), lit));
    v.labels_always = true;
    assert!(label_shown(&v, &hl, other));
    assert!(label_shown(&v, &Highlight::default(), lit));
}

#[test]
fn the_constants_the_view_reads() {
    assert!(close(NODE_STEPPED, 0.30));
    assert!(close(EDGE_STEPPED, 0.14));
    assert!(close(EDGE_WIDTH, 1.5));
    assert!(close(EDGE_LIT_WIDTH, 2.2));
}

#[test]
fn the_level_of_detail_follows_the_zoom() {
    assert_eq!(level_of_detail(1.0), Lod::Full);
    assert_eq!(level_of_detail(0.56), Lod::Full);
    assert_eq!(level_of_detail(0.55), Lod::Names);
    assert_eq!(level_of_detail(0.40), Lod::Names);
    assert_eq!(level_of_detail(0.39), Lod::Marks);
    // The zoom keys land on hundredths.
    assert_eq!(
        level_of_detail(((0.66 - 0.1) * 100.0_f64).round() / 100.0),
        Lod::Full
    );
}

proptest! {
    #[test]
    fn the_lit_set_is_drawn_and_is_the_neighbourhood_of_what_is_pointed_at(
        diagram in 0usize..5,
        pick in 0usize..200,
        relation in any::<bool>(),
    ) {
        let d = [Diagram::Context, Diagram::Containers, Diagram::Components, Diagram::Data, Diagram::Pipelines][diagram];
        let mut v = laid(demo_model(), d);
        let l = layout(&v);
        if relation && !l.edges.is_empty() {
            let k = pick % l.edges.len();
            v.hover.clone_from(&l.edges[k].relation);
            let hl = highlight(&v, &l);
            if let Some(r) = &l.edges[k].relation {
                let k = l.edge_of(r).unwrap();
                let e = &l.edges[k];
                prop_assert_eq!(hl.lit_nodes, set([e.from, e.to]));
                prop_assert_eq!(hl.lit_edges, set([k]));
            }
        } else if !l.nodes.is_empty() {
            let i = pick % l.nodes.len();
            v.hover.clone_from(&l.nodes[i].id);
            let hl = highlight(&v, &l);
            prop_assert!(hl.lit_nodes.iter().all(|n| *n < l.nodes.len()));
            prop_assert!(hl.lit_edges.iter().all(|k| *k < l.edges.len()));
            if l.nodes[i].id.is_some() {
                let (nodes, edges) = brute(&l, i);
                prop_assert_eq!(hl.lit_nodes, nodes);
                prop_assert_eq!(hl.lit_edges, edges);
            } else {
                prop_assert_eq!(hl, Highlight::default());
            }
        }
    }
}

// ------------------------------------------------------------------ the fade

const T: i64 = 1_000_000;

/// Hovers `name` (or nothing) at `now` as the store's touch does.
fn hover(v: &mut ArchView, name: Option<&str>, reduce: bool, now: i64) -> bool {
    let id = name.map(|n| part(v, n));
    touch(v, reduce, now, |v| {
        if v.hover == id {
            return false;
        }
        v.hover = id;
        true
    })
}

fn frame(v: &ArchView, now: i64) -> HighlightFrame {
    let l = layout(v);
    let hl = highlight(v, &l);
    highlight_frame(v, &l, &hl, v.motion, now)
}

#[test]
fn a_hover_fades_from_what_was_on_screen_over_140_ms() {
    let mut v = laid(mini(), Diagram::Containers);
    assert!(hover(&mut v, Some("web"), false, T));
    assert_eq!(v.flow_since_ms, T);
    let fade = v.fade.clone().expect("a fade");
    assert_eq!(fade.started_ms, T);
    // At the start the frame is what was on screen: everything at full strength.
    let f = frame(&v, T);
    assert!(!f.done);
    assert!(f.nodes.iter().chain(&f.edges).all(|o| close(*o, 1.0)));
    // Half-way.
    let f = frame(&v, T + 70);
    let e = ease_out_cubic(0.5);
    assert!(!f.done);
    assert!(close(f.nodes[ix(&v, "db")], 1.0 - (1.0 - NODE_STEPPED) * e));
    assert!(close(f.nodes[ix(&v, "web")], 1.0));
    assert!(close(
        f.edges[link(&v, "api", "db")],
        1.0 - (1.0 - EDGE_STEPPED) * e
    ));
    assert!(close(f.edges[link(&v, "web", "api")], 1.0));
    // Over at 140 ms: the targets.
    for now in [T + i64::from(HIGHLIGHT_MS), T + 5_000] {
        let f = frame(&v, now);
        assert!(f.done);
        assert!(close(f.nodes[ix(&v, "db")], NODE_STEPPED));
        assert!(close(f.nodes[ix(&v, "api")], 1.0));
        assert!(close(f.edges[link(&v, "api", "db")], EDGE_STEPPED));
    }
}

#[test]
fn a_second_change_in_mid_fade_starts_where_the_first_had_got_to() {
    let half = 1.0 - (1.0 - NODE_STEPPED) * ease_out_cubic(0.5);
    let e = ease_out_cubic(0.5);

    // The worker was on its way down; lit again, it rises from where it was.
    let mut v = laid(mini(), Diagram::Containers);
    hover(&mut v, Some("web"), false, T);
    hover(&mut v, Some("db"), false, T + 70);
    let fade = v.fade.clone().unwrap();
    assert_eq!(fade.started_ms, T + 70);
    assert!(close(fade.nodes[ix(&v, "worker")], half));
    let f = frame(&v, T + 140);
    assert!(close(f.nodes[ix(&v, "worker")], half + (1.0 - half) * e));

    // Both step back: web was lit and admin half-way down, so they start apart.
    let mut v = laid(mini(), Diagram::Containers);
    hover(&mut v, Some("web"), false, T);
    hover(&mut v, Some("worker"), false, T + 70);
    let fade = v.fade.clone().unwrap();
    let (web, admin) = (ix(&v, "web"), ix(&v, "admin"));
    assert!(close(fade.nodes[web], 1.0));
    assert!(close(fade.nodes[admin], half));
    let f = frame(&v, T + 140);
    assert!(close(f.nodes[web], 1.0 + (NODE_STEPPED - 1.0) * e));
    assert!(close(f.nodes[admin], half + (NODE_STEPPED - half) * e));
    assert!(!close(f.nodes[web], f.nodes[admin]));
}

#[test]
fn a_touch_that_keeps_the_highlight_stores_no_fade() {
    let mut v = laid(mini(), Diagram::Containers);
    assert!(touch(&mut v, false, T, |v| {
        v.zoom = 0.5;
        true
    }));
    assert_eq!(v.fade, None);
    assert_eq!(v.flow_since_ms, T);
    // An edit that changes nothing is no touch at all.
    assert!(!touch(&mut v, false, T + 10, |_| false));
    assert_eq!(v.flow_since_ms, T);
    // A fade in progress is kept by a touch that does not change the highlight.
    hover(&mut v, Some("web"), false, T + 20);
    let fade = v.fade.clone();
    assert!(fade.is_some());
    touch(&mut v, false, T + 40, |v| {
        v.zoom = 0.6;
        true
    });
    assert_eq!(v.fade, fade);
}

#[test]
fn with_motion_off_no_fade_is_made_and_the_end_state_shows_at_once() {
    for (switch, reduce) in [(false, false), (true, true)] {
        let mut v = laid(mini(), Diagram::Containers);
        v.motion = switch;
        assert!(hover(&mut v, Some("web"), reduce, T));
        assert_eq!(v.fade, None);
        let l = layout(&v);
        let hl = highlight(&v, &l);
        let f = highlight_frame(&v, &l, &hl, switch && !reduce, T);
        assert!(f.done);
        assert!(close(f.nodes[ix(&v, "db")], NODE_STEPPED));
        assert!(close(f.edges[link(&v, "api", "db")], EDGE_STEPPED));
        hover(&mut v, Some("db"), reduce, T + 50);
        assert_eq!(v.fade, None);
    }
    // Turning motion off clears a fade.
    let mut v = laid(mini(), Diagram::Containers);
    hover(&mut v, Some("web"), false, T);
    assert!(v.fade.is_some());
    touch(&mut v, false, T + 10, |v| {
        v.motion = false;
        true
    });
    assert_eq!(v.fade, None);
    // A fade the view still holds is ignored while motion is off.
    let mut v = laid(mini(), Diagram::Containers);
    hover(&mut v, Some("web"), false, T);
    let l = layout(&v);
    let hl = highlight(&v, &l);
    assert!(highlight_frame(&v, &l, &hl, false, T).done);
}

#[test]
fn drawn_means_a_part_or_a_relation_of_the_layout() {
    let v = laid(mini(), Diagram::Containers);
    let l = layout(&v);
    let api = part(&v, "api");
    let r = l.edges[0].relation.clone().unwrap();
    assert!(is_drawn(Some(&l), &api) && is_drawn_part(Some(&l), &api));
    assert!(is_drawn(Some(&l), &r) && !is_drawn_part(Some(&l), &r));
    assert!(!is_drawn(None, &api));
    assert!(!is_drawn(
        Some(&l),
        &ElementId::parse("ctr:svc/gone#gone").unwrap()
    ));
}

// ------------------------------------------------------------------ quiet lines and names far out

/// An api called by `n` workers: `n` links.
fn busy(n: usize) -> ArchModel {
    model(|m| {
        let api = ctr("api", ContainerKind::Api);
        let workers: Vec<_> = (0..n)
            .map(|i| ctr(&format!("w{i:02}"), ContainerKind::Worker))
            .collect();
        m.relations = workers
            .iter()
            .map(|w| rel(&w.id, &api.id, RelationKind::Calls, "calls"))
            .collect();
        m.containers = std::iter::once(api).chain(workers).collect();
    })
}

#[test]
fn above_40_links_a_link_at_rest_settles_at_half_strength_and_at_40_at_full() {
    let v = laid(busy(41), Diagram::Containers);
    let l = layout(&v);
    assert_eq!(l.edges.len(), 41);
    assert!(close(EDGE_QUIET, 0.5));
    let f = frame(&v, T);
    assert!(f.done);
    assert!(
        f.edges.iter().all(|e| close(*e, EDGE_QUIET)),
        "{:?}",
        f.edges
    );
    // The cards lead: they stay at full strength.
    assert!(f.nodes.iter().all(|n| close(*n, 1.0)));
    let v = laid(busy(40), Diagram::Containers);
    assert_eq!(layout(&v).edges.len(), 40);
    let f = frame(&v, T);
    assert!(f.edges.iter().all(|e| close(*e, 1.0)), "{:?}", f.edges);
}

#[test]
fn in_a_busy_layout_a_hovered_parts_links_come_up_and_the_rest_step_back_with_motion_on_and_off() {
    for motion in [true, false] {
        let mut v = laid(busy(41), Diagram::Containers);
        v.motion = motion;
        let w = ix(&v, "w07");
        let own = link(&v, "w07", "api");
        let other = link(&v, "w08", "api");
        let before = frame(&v, T);
        assert!(close(before.edges[own], EDGE_QUIET));
        assert!(hover(&mut v, Some("w07"), false, T));
        let l = layout(&v);
        let hl = highlight(&v, &l);
        assert_eq!(edge_strength(&hl, &l, own), Strength::Lit);
        assert_eq!(edge_strength(&hl, &l, other), Strength::Stepped);
        // Settled: the part's own link at full strength, the others stepped back.
        let end = frame(&v, T + i64::from(HIGHLIGHT_MS));
        assert!(end.done);
        assert!(close(end.edges[own], 1.0));
        assert!(close(end.edges[other], EDGE_STEPPED));
        assert!(close(end.nodes[w], 1.0));
        if motion {
            // The fade starts from the quiet line on screen.
            let mid = frame(&v, T + i64::from(HIGHLIGHT_MS / 2));
            assert!(!mid.done);
            assert!(mid.edges[own] > EDGE_QUIET && mid.edges[own] < 1.0);
        } else {
            assert_eq!(v.fade, None);
            assert!(frame(&v, T).done);
        }
        // Pointing away: the links settle back at the quiet strength.
        hover(&mut v, None, false, T + 1_000);
        let back = frame(&v, T + 1_000 + i64::from(HIGHLIGHT_MS));
        assert!(close(back.edges[own], EDGE_QUIET));
        assert!(close(back.edges[other], EDGE_QUIET));
    }
}

#[test]
fn a_cards_name_has_the_floor_of_the_link_labels() {
    assert!((NAME_MIN_FONT - crate::architecture::LABEL_MIN_FONT).abs() < f64::EPSILON);
    assert!((NAME_MIN_FONT - 9.0).abs() < f64::EPSILON);
}
