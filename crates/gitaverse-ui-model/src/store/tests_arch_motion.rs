//! Architecture in the store, what answers and what moves (ui-spec.md sections 15.6 to 15.8):
//! hover, the keyboard's part and the canvas's focus as state that publishes once per change and
//! lays nothing out; the fade of a change of highlight; the transition of a new layout and the
//! timer that ends it; the Motion switch and the system's reduced motion; the touches that wake
//! the dots.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::analysis::Move;
use crate::architecture::{
    ArchDiscovery, ArchModel, ArchView, Diagram, ElementId, LegendKey, SavedFile, TRANSITION_MS,
    Tone, demo_model, flow_level,
};
use crate::bridge::GitBridge;
use crate::demo::DEMO_NOW;
use crate::state::AppState;
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, ManualExecutor};

const SHOP: &str = "/home/ana/code/shop";

struct World {
    clock: FakeClock,
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Arc<FakeBridge>,
}

/// A store with [`SHOP`] open.
fn shop() -> World {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let bridge = FakeBridge::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    ex.run(store.start());
    ex.settle();
    ex.run(store.open_repository(SHOP));
    ex.settle();
    World {
        clock,
        ex,
        store,
        bridge,
    }
}

/// [`shop`] with Architecture shown on the Containers diagram.
fn containers() -> World {
    let w = shop();
    w.store.show_architecture();
    w.ex.settle();
    w.store.set_arch_diagram(Diagram::Containers);
    assert!(w.view().layout.is_some());
    w
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn view(&self) -> ArchView {
        self.st().active_architecture().cloned().expect("a view")
    }

    fn part(&self, name: &str) -> ElementId {
        self.view()
            .layout
            .unwrap()
            .nodes
            .iter()
            .find(|n| n.title == name)
            .and_then(|n| n.id.clone())
            .unwrap_or_else(|| panic!("no part {name}"))
    }

    /// Counts the published changes from now on.
    fn publishes(&self) -> (Arc<AtomicUsize>, gitaverse_kernel::Release) {
        let n = Arc::new(AtomicUsize::new(0));
        let m = Arc::clone(&n);
        let guard = self.store.subscribe(move || {
            m.fetch_add(1, Ordering::SeqCst);
        });
        (n, guard)
    }

    /// Answers the next discoveries of [`SHOP`] with `model` and reads the folder again.
    fn rediscover(&self, model: ArchModel) {
        self.bridge.lock().architecture.discoveries.insert(
            SHOP.to_owned(),
            Ok(ArchDiscovery {
                model: Arc::new(model),
                saved: SavedFile::Missing,
                saved_document: None,
            }),
        );
        self.store.refresh_architecture();
        self.ex.settle();
    }

    fn level(&self) -> f32 {
        let s = self.st();
        flow_level(&s, s.active_architecture().unwrap(), self.store.now_ms())
    }
}

/// The demo model without the worker (and its links).
fn without_worker() -> ArchModel {
    let mut m = demo_model();
    let w = ElementId::container("services/worker", "worker");
    m.containers.retain(|c| c.id != w);
    m.relations.retain(|r| r.from != w && r.to != w);
    m
}

/// The demo model without the cache (and its links).
fn without_cache() -> ArchModel {
    let mut m = demo_model();
    let cache = ElementId::container("docker-compose.yml", "redis");
    assert!(m.containers.iter().any(|c| c.id == cache));
    m.containers.retain(|c| c.id != cache);
    m.relations.retain(|r| r.from != cache && r.to != cache);
    m
}

// ------------------------------------------------------------------ answering

#[test]
fn a_hover_publishes_once_and_computes_no_layout() {
    let w = containers();
    let built = w.store.arch_layouts_built();
    let before = w.view().layout.unwrap();
    let api = w.part("api");
    let (n, _guard) = w.publishes();
    for _ in 0..5 {
        w.store.set_arch_hover(Some(api.clone()));
    }
    assert_eq!(n.load(Ordering::SeqCst), 1);
    assert_eq!(w.view().hover, Some(api));
    // The labels of the hovered part are read from the places the layout holds: the same
    // layout, placed once.
    let v = w.view();
    let after = v.layout.clone().unwrap();
    assert!(Arc::ptr_eq(&before, &after));
    let hl = crate::architecture::highlight(&v, &after);
    assert!(hl.centre.is_some());
    assert!(!crate::architecture::shown_label_boxes(&v, &after, &hl, 0.64).is_empty());
    w.store
        .set_arch_legend_hover(Some(LegendKey::Tone(Tone::Cache)));
    w.store
        .set_arch_legend_hover(Some(LegendKey::Tone(Tone::Cache)));
    w.store.set_arch_labels_always(true);
    w.store.set_arch_labels_always(true);
    assert_eq!(n.load(Ordering::SeqCst), 3);
    // A part this diagram does not draw is not kept.
    w.store
        .set_arch_hover(Some(ElementId::parse("ctr:svc/gone#gone").unwrap()));
    assert_eq!(w.view().hover, None);
    w.store.set_arch_hover(None);
    assert_eq!(n.load(Ordering::SeqCst), 4);
    assert_eq!(w.store.arch_layouts_built(), built);
}

#[test]
fn the_keyboard_walks_the_drawn_parts() {
    let w = containers();
    let built = w.store.arch_layouts_built();
    let layout = w.view().layout.unwrap();
    let first = layout.lanes[0].nodes[0];
    // From no part, a move lands on the first.
    w.store.move_arch_cursor(Move::Down);
    assert_eq!(w.view().cursor, layout.nodes[first].id);
    let mut seen = vec![first];
    for dir in [
        Move::Down,
        Move::Right,
        Move::Right,
        Move::Down,
        Move::Left,
        Move::Up,
        Move::Right,
        Move::Right,
        Move::Right,
    ] {
        w.store.move_arch_cursor(dir);
        let at = layout.node_of(w.view().cursor.as_ref().unwrap()).unwrap();
        seen.push(at);
    }
    assert!(seen.iter().all(|i| *i < layout.nodes.len()));
    assert!(seen.len() > 1 && seen.windows(2).any(|p| p[0] != p[1]));
    w.store.arch_cursor_last();
    let last = *layout.lanes.last().unwrap().nodes.last().unwrap();
    assert_eq!(w.view().cursor, layout.nodes[last].id);
    w.store.arch_cursor_first();
    assert_eq!(w.view().cursor, layout.nodes[first].id);
    // A part that is not drawn is not kept.
    w.store
        .set_arch_cursor(Some(ElementId::parse("ctr:svc/gone#gone").unwrap()));
    assert_eq!(w.view().cursor, None);
    assert_eq!(w.store.arch_layouts_built(), built);
}

#[test]
fn the_canvas_focus_publishes_once_per_change() {
    let w = containers();
    let (n, _guard) = w.publishes();
    w.store.set_arch_canvas_focus(true);
    w.store.set_arch_canvas_focus(true);
    assert_eq!(n.load(Ordering::SeqCst), 1);
    assert!(w.view().canvas_focus);
    w.store.set_arch_canvas_focus(false);
    w.store.set_arch_canvas_focus(false);
    assert_eq!(n.load(Ordering::SeqCst), 2);
    w.store.toggle_arch_legend();
    assert!(!w.view().legend_open);
    w.store.toggle_arch_legend();
    assert!(w.view().legend_open);
}

#[test]
fn a_hover_fades_and_a_new_layout_clears_the_fade_and_lets_go_of_what_it_does_not_draw() {
    let w = containers();
    let now = w.store.now_ms();
    w.store.set_arch_hover(Some(w.part("worker")));
    let fade = w.view().fade.expect("a fade");
    assert_eq!(fade.started_ms, now);
    assert_eq!(fade.nodes.len(), w.view().layout.unwrap().nodes.len());
    assert!(fade.nodes.iter().all(|o| (*o - 1.0).abs() < 1e-6));
    w.store.set_arch_cursor(Some(w.part("worker")));
    w.rediscover(without_worker());
    let v = w.view();
    assert_eq!(v.fade, None);
    assert_eq!(v.hover, None);
    assert_eq!(v.cursor, None);
}

// ------------------------------------------------------------------ transitions

#[test]
fn a_different_model_while_shown_moves_there_and_the_clock_ends_it() {
    let w = containers();
    let old = w.view().layout.unwrap();
    let now = w.store.now_ms();
    w.rediscover(without_worker());
    let v = w.view();
    let t = v.transition.clone().expect("a transition");
    assert!(Arc::ptr_eq(&t.from, &old));
    assert!(Arc::ptr_eq(&t.to, v.layout.as_ref().unwrap()));
    assert_eq!((t.started_ms, t.duration_ms), (now, TRANSITION_MS));
    assert!(t.pulses.is_empty());
    // The dots pause while the links move.
    assert!(w.level().abs() < 1e-6);
    w.clock.advance_ms(u64::from(TRANSITION_MS) - 1);
    assert!(w.view().transition.is_some());
    w.clock.advance_ms(1);
    assert_eq!(w.view().transition, None);
    assert!((w.level() - 1.0).abs() < 1e-6);
}

#[test]
fn a_second_change_replaces_the_first_and_the_first_timer_leaves_it_alone() {
    let w = containers();
    w.rediscover(without_worker());
    let first = w.view().transition.unwrap();
    w.clock.advance_ms(200);
    w.rediscover(without_cache());
    let second = w.view().transition.unwrap();
    assert_ne!(first.id, second.id);
    assert!(Arc::ptr_eq(&second.from, &first.to));
    // When the first would have ended, the second goes on.
    w.clock.advance_ms(u64::from(TRANSITION_MS) - 200);
    assert_eq!(w.view().transition.map(|t| t.id), Some(second.id));
    w.clock.advance_ms(200);
    assert_eq!(w.view().transition, None);
    // A stale id ends nothing.
    w.rediscover(demo_model());
    let third = w.view().transition.unwrap();
    w.store.finish_arch_transition(first.id);
    assert_eq!(w.view().transition.map(|t| t.id), Some(third.id));
}

#[test]
fn a_change_of_diagram_moves_nothing() {
    let w = containers();
    assert_eq!(w.view().transition, None);
    w.store.set_arch_diagram(Diagram::Context);
    assert!(w.view().layout.is_some());
    assert_eq!(w.view().transition, None);
    w.store.set_arch_diagram(Diagram::Overview);
    w.store.set_arch_diagram(Diagram::Containers);
    assert_eq!(w.view().transition, None);
}

#[test]
fn the_first_layout_of_a_tab_arrives() {
    let w = shop();
    w.bridge.lock().architecture.hold_discoveries = true;
    w.store.show_architecture();
    w.store.set_arch_diagram(Diagram::Containers);
    assert!(w.view().layout.is_none());
    w.bridge.release_discovery(0);
    w.ex.settle();
    let v = w.view();
    let t = v.transition.expect("everything arrives");
    assert!(t.from.nodes.is_empty() && t.from.edges.is_empty());
    assert_eq!(t.from.diagram, Diagram::Containers);
    assert!(Arc::ptr_eq(&t.to, v.layout.as_ref().unwrap()));
    // A model that arrives on the Overview: the diagram opened later does not arrive.
    let w = shop();
    w.store.show_architecture();
    w.ex.settle();
    w.store.set_arch_diagram(Diagram::Containers);
    assert_eq!(w.view().transition, None);
}

#[test]
fn with_motion_off_nothing_moves_and_a_running_transition_ends_at_once() {
    // The switch.
    let w = containers();
    w.rediscover(without_worker());
    assert!(w.view().transition.is_some());
    assert_eq!(w.store.arch_transition_timers(), [SHOP]);
    w.store.set_arch_motion(false);
    assert_eq!(w.view().transition, None);
    assert!(w.store.arch_transition_timers().is_empty());
    w.rediscover(demo_model());
    w.store.set_arch_hover(Some(w.part("api")));
    let v = w.view();
    assert!(!v.motion);
    assert_eq!(v.transition, None);
    assert_eq!(v.fade, None);
    assert!(w.level().abs() < 1e-6);
    // On again: the next change moves, and turning it on is a touch.
    w.store.set_arch_motion(true);
    assert!((w.level() - 1.0).abs() < 1e-6);
    w.rediscover(without_worker());
    assert!(w.view().transition.is_some());

    // The system's reduced motion.
    let w = containers();
    w.rediscover(without_worker());
    w.store.set_arch_hover(Some(w.part("api")));
    assert!(w.view().fade.is_some());
    assert_eq!(w.store.arch_transition_timers(), [SHOP]);
    w.store.set_reduce_motion(true);
    assert!(w.st().reduce_motion);
    assert_eq!(w.view().transition, None);
    assert_eq!(w.view().fade, None);
    assert!(w.store.arch_transition_timers().is_empty());
    w.rediscover(demo_model());
    w.store.set_arch_hover(Some(w.part("web")));
    let v = w.view();
    assert!(v.motion, "the switch stays as the user left it");
    assert_eq!(v.transition, None);
    assert_eq!(v.fade, None);
    assert!(w.level().abs() < 1e-6);
    let (n, _guard) = w.publishes();
    w.store.set_reduce_motion(true);
    assert_eq!(n.load(Ordering::SeqCst), 0);
    w.store.set_reduce_motion(false);
    assert!(!w.st().reduce_motion);
}

#[test]
fn hiding_architecture_and_closing_the_tab_drop_the_timer() {
    let w = containers();
    w.rediscover(without_worker());
    assert_eq!(w.store.arch_transition_timers(), [SHOP]);
    w.store.hide_architecture();
    let s = w.st();
    let v = s.architecture.views.get(SHOP).unwrap();
    assert_eq!(v.transition, None);
    assert!(w.store.arch_transition_timers().is_empty());
    // Hidden, a new model sets none.
    w.rediscover(demo_model());
    assert_eq!(
        w.st().architecture.views.get(SHOP).unwrap().transition,
        None
    );

    let w = containers();
    w.rediscover(without_worker());
    assert_eq!(w.store.arch_transition_timers(), [SHOP]);
    let active = w.st().active;
    w.store.close_tab(active);
    assert!(!w.st().architecture.views.contains_key(SHOP));
    assert!(w.store.arch_transition_timers().is_empty());
    // The clock ends the transition and drops its timer too.
    let w = containers();
    w.rediscover(without_worker());
    w.clock.advance_ms(u64::from(TRANSITION_MS));
    assert!(w.store.arch_transition_timers().is_empty());
    // And so does dispose.
    w.rediscover(demo_model());
    assert_eq!(w.store.arch_transition_timers(), [SHOP]);
    w.store.dispose();
    assert!(w.store.arch_transition_timers().is_empty());
}

// ------------------------------------------------------------------ the touches that wake the dots

#[test]
fn every_touch_of_the_diagram_wakes_the_dots_and_a_still_one_rests() {
    let w = containers();
    let step = |w: &World| w.clock.advance_ms(1_000);
    let since = |w: &World| w.view().flow_since_ms;
    let woke = |w: &World, what: &str| assert_eq!(since(w), w.store.now_ms(), "{what}");

    // A new layout.
    woke(&w, "the first layout");
    step(&w);
    w.store.set_arch_hover(Some(w.part("api")));
    woke(&w, "a hover");
    step(&w);
    w.store.move_arch_cursor(Move::Down);
    woke(&w, "a move of the cursor");
    step(&w);
    w.store.select_arch_element(Some(w.part("web")));
    woke(&w, "a selection");
    step(&w);
    w.store
        .set_arch_legend_hover(Some(LegendKey::Tone(Tone::Database)));
    woke(&w, "a legend entry");
    step(&w);
    w.store.arch_zoom_out();
    woke(&w, "a zoom");
    step(&w);
    w.store.set_arch_diagram(Diagram::Context);
    woke(&w, "a change of diagram");
    step(&w);
    w.store.wake_arch_flow();
    woke(&w, "the window in front, the end of a pan");
    w.store.set_arch_diagram(Diagram::Containers);
    step(&w);
    w.rediscover(without_cache());
    woke(&w, "a new layout");

    // Actions that change nothing are no touch.
    let at = since(&w);
    step(&w);
    w.store.set_arch_diagram(Diagram::Containers);
    w.store.select_arch_element(Some(w.part("web")));
    w.store
        .set_arch_legend_hover(Some(LegendKey::Tone(Tone::Database)));
    w.store.set_arch_canvas_focus(false);
    w.store.set_arch_zoom(w.view().zoom);
    assert_eq!(since(&w), at);

    // The dots run ten seconds after the last touch, then rest.
    w.store.wake_arch_flow();
    assert!((w.level() - 1.0).abs() < 1e-6);
    w.clock.advance_ms(9_000);
    assert!((w.level() - 1.0).abs() < 1e-6);
    w.clock.advance_ms(500);
    assert!((w.level() - 0.5).abs() < 1e-6);
    w.clock.advance_ms(500);
    assert!(w.level().abs() < 1e-6);
    w.store.set_arch_hover(Some(w.part("web")));
    assert!((w.level() - 1.0).abs() < 1e-6);
}
