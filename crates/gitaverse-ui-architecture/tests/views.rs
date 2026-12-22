//! The Architecture view on GPUI's headless test platform (ui-spec.md sections 2 to 7 and 15):
//! the whole-view states, the tabs and the canvas at the layout's rectangles, selection and
//! evidence, the highlight and its fade, the legend, the dots and their rest, what a tick
//! redraws, the glide, a transition, the outline, the canvas keys, the limits,
//! Save and Export, and the three themes.
//!
//! The test platform has no text system and records no accessibility tree, so the tests find
//! elements by their debug selectors (the cards carry markers of what they were painted with)
//! and check the store's state; the texts come from `gitaverse_ui_model::architecture`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty or a non-empty list reads best as is_empty"
)]

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_testing::FakeClock;
use gitaverse_ui_architecture::{ArchitectureView, color_tag};
use gitaverse_ui_model::analysis::Move;
use gitaverse_ui_model::architecture::{
    ArchDiscovery, ArchLayout, ArchModel, ArchStatus, ArchView, CARD_LINE, CARD_NAME_ROW, Cut,
    Diagram, ElementId, ElementKind, GLIDE_MS, HIGHLIGHT_MS, INVALID_TEXT, LegendKey, Lod,
    MAX_PARTS, NEWER_TEXT, NODE_STEPPED, STALE_TEXT, SavedFile, Shape, TRANSITION_MS, Tone,
    arch_move, cuts_text, demo_model, is_canvas, left_out_text, level_of_detail, placeholder_text,
    privacy_text,
};
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_model::test_support::{FakeBridge, bridge_error};
use gitaverse_ui_model::{AppStore, GitBridge, StoreDeps, ThemeKind, ViewHooks};
use gitaverse_ui_theme::{IconName, StoreHandle, Theme};
use gpui::{
    AppContext as _, Bounds, Entity, Modifiers, MouseButton, Pixels, Point, ScrollDelta,
    ScrollWheelEvent, TestAppContext, TouchPhase, VisualTestContext, point, px, size,
};

const SHOP: &str = "/home/ana/code/shop";
/// The band along a card's left edge (ui-spec.md section 5.1: 5 px).
const BAND: f32 = 5.0;
/// A card's plain border (ui-spec.md section 5.1: 1 px).
const BORDER: f32 = 1.0;
/// Where a picture larger than the canvas starts (the mock's `fitView`).
const FIT_EDGE: f32 = 8.0;
/// The floor of the automatic fit (the mock's).
const AUTO_FIT_MIN: f64 = 0.5;
/// The largest zoom a fit chooses (the mock's).
const FIT_MAX: f64 = 1.25;
/// How far a fitted picture keeps its cards from the corner controls.
const CORNER_CLEAR: f32 = 6.0;
/// The corner controls' distance from the canvas's bottom right corner.
const CORNER_INSET: f32 = 10.0;
/// The view's window at the app's default size (the window's height less the title bar, the
/// toolbar and the status bar).
const DEFAULT_VIEW: (f32, f32) = (1440.0, 738.0);

struct Win<'a> {
    store: Arc<AppStore>,
    clock: FakeClock,
    view: Entity<ArchitectureView>,
    bridge: Option<Arc<FakeBridge>>,
    window: &'a mut VisualTestContext,
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

/// A window with the Architecture view over a store on the test's executor, with a
/// `FakeClock` at the demo's time.
fn open(cx: &mut TestAppContext, bridge: Option<Arc<FakeBridge>>) -> Win<'_> {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = cx.executor();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: bridge.clone().map(|b| b as Arc<dyn GitBridge>),
        spawn: Arc::new(move |f| ex.spawn(f).detach()),
    });
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let (view, window) =
        cx.add_window_view(move |window, cx| ArchitectureView::new(handle, window, cx));
    window.simulate_resize(size(px(1440.0), px(900.0)));
    // The window is in front: the dots run only then, and focus events are delivered only then.
    window.update(|window, _| window.activate_window());
    window.run_until_parked();
    Win {
        store,
        clock,
        view,
        bridge,
        window,
    }
}

/// The demo repository with its Architecture shown (the demo model, no bridge).
fn demo(cx: &mut TestAppContext) -> Win<'_> {
    let mut w = open(cx, None);
    w.store.open_demo();
    w.store.show_architecture();
    // Architecture opens with its outline closed (the owner's decision D3 of 2026-12-17); the
    // world opens it once, so that every test of the outline and of the canvas's size runs as
    // before.
    w.store.toggle_arch_outline();
    w.settle();
    assert_eq!(w.v().status, ArchStatus::Ready);
    w
}

/// [`demo`] on `diagram`.
fn demo_on(cx: &mut TestAppContext, diagram: Diagram) -> Win<'_> {
    let mut w = demo(cx);
    w.store.set_arch_diagram(diagram);
    w.settle();
    w
}

/// `/home/ana/code/shop` through the fake bridge, its discovery answering `discovery` (the
/// demo model by default), with Architecture shown.
fn shop(cx: &mut TestAppContext, discovery: Option<ArchDiscovery>) -> Win<'_> {
    let bridge = FakeBridge::new();
    if let Some(d) = discovery {
        bridge
            .lock()
            .architecture
            .discoveries
            .insert(SHOP.to_owned(), Ok(d));
    }
    shop_with(cx, bridge)
}

fn shop_with(cx: &mut TestAppContext, bridge: Arc<FakeBridge>) -> Win<'_> {
    let ex = cx.executor();
    let mut w = open(cx, Some(bridge));
    ex.spawn(w.store.open_repository(SHOP)).detach();
    w.settle();
    w.store.show_architecture();
    w.store.toggle_arch_outline();
    w.settle();
    w
}

fn found(model: ArchModel) -> ArchDiscovery {
    ArchDiscovery {
        model: Arc::new(model),
        saved: SavedFile::Missing,
        saved_document: None,
    }
}

/// The demo model with `n` more components in its first component's layer and containers (so
/// that the Components diagram folds most of them into a group node).
fn with_components(n: usize) -> ArchModel {
    let mut m = demo_model();
    let template = m.components.first().cloned().expect("a component");
    for i in 0..n {
        let mut c = template.clone();
        let dir = format!("packages/extra-{i:04}");
        c.id = ElementId::component_package(&dir);
        c.name = Arc::from(format!("extra-{i:04}"));
        c.root = Arc::from(dir);
        m.components.push(c);
    }
    m
}

/// The demo model with `n` more containers (clones of its first one).
fn with_containers(n: usize) -> ArchModel {
    let mut m = demo_model();
    let template = m.containers.first().cloned().expect("a container");
    for i in 0..n {
        let mut c = template.clone();
        let name = format!("svc-{i:04}");
        c.id = ElementId::container(&format!("services/{name}"), &name);
        c.name = Arc::from(name);
        m.containers.push(c);
    }
    m
}

impl Win<'_> {
    fn settle(&mut self) {
        for _ in 0..3 {
            self.window.run_until_parked();
        }
    }

    fn v(&self) -> ArchView {
        self.store
            .state()
            .active_architecture()
            .cloned()
            .expect("a view")
    }

    fn layout(&self) -> Arc<ArchLayout> {
        self.v().layout.expect("a layout")
    }

    fn bridge(&self) -> &Arc<FakeBridge> {
        self.bridge.as_ref().expect("a bridge")
    }

    fn bounds(&mut self, selector: &str) -> Bounds<Pixels> {
        self.window
            .debug_bounds(leak(selector))
            .unwrap_or_else(|| panic!("no element {selector}"))
    }

    fn has(&mut self, selector: &str) -> bool {
        self.window.debug_bounds(leak(selector)).is_some()
    }

    fn click(&mut self, selector: &str) {
        let b = self.bounds(selector);
        self.window.simulate_click(b.center(), Modifiers::none());
        self.settle();
    }

    /// Clicks `selector` near its left edge (a row whose middle holds another button).
    fn click_start(&mut self, selector: &str) {
        let b = self.bounds(selector);
        let at = point(b.origin.x + px(6.0), b.center().y);
        self.window.simulate_click(at, Modifiers::none());
        self.settle();
    }

    fn hover(&mut self, selector: &str) {
        let b = self.bounds(selector);
        self.window
            .simulate_mouse_move(b.center(), None, Modifiers::none());
        self.settle();
    }

    /// Moves the pointer onto the privacy line, off every part and row.
    fn leave(&mut self) {
        let line = privacy_text(&self.v());
        self.hover(&format!("arch-privacy:{line}"));
    }

    fn keys(&mut self, keystrokes: &str) {
        self.window.simulate_keystrokes(keystrokes);
        self.settle();
    }

    /// The key of the drawn part named `title`.
    fn part(&self, title: &str) -> String {
        self.layout()
            .nodes
            .iter()
            .find(|n| n.title == title)
            .map_or_else(|| panic!("no part {title}"), |n| n.key.clone())
    }

    fn id_of(&self, title: &str) -> ElementId {
        self.layout()
            .nodes
            .iter()
            .find(|n| n.title == title)
            .and_then(|n| n.id.clone())
            .unwrap_or_else(|| panic!("no part {title}"))
    }

    fn focus_canvas(&mut self) {
        let view = self.view.clone();
        self.window.update(|window, cx| {
            let handle = view.read(cx).diagram().read(cx).focus_handle().clone();
            window.focus(&handle, cx);
        });
        self.settle();
    }

    fn focus_outline(&mut self) {
        let view = self.view.clone();
        self.window.update(|window, cx| {
            let handle = view.read(cx).outline().read(cx).focus_handle().clone();
            window.focus(&handle, cx);
        });
        self.settle();
    }

    /// Advances the store's clock (firing its timers) by `ms`.
    fn advance(&mut self, ms: u64) {
        self.clock.advance_ms(ms);
        self.settle();
    }

    /// Advances the store's clock and the test executor's clock (the views' timers) by `ms`.
    fn advance_both(&mut self, ms: u64) {
        self.clock.advance_ms(ms);
        self.window
            .executor()
            .advance_clock(Duration::from_millis(ms));
        self.settle();
    }

    /// Delivers the frame a view asked for and draws it.
    fn next_frame(&mut self) {
        self.window.update(|window, cx| {
            window.simulate_next_frame(cx);
        });
        self.settle();
    }

    fn opacity(&mut self, key: &str) -> f32 {
        let view = self.view.clone();
        let key = key.to_owned();
        self.window.update(|_, cx| {
            view.read(cx)
                .diagram()
                .read(cx)
                .card_opacity(&key)
                .unwrap_or_else(|| panic!("no card {key}"))
        })
    }

    fn drawn_zoom(&mut self) -> f64 {
        let view = self.view.clone();
        self.window
            .update(|_, cx| view.read(cx).diagram().read(cx).drawn_zoom())
    }

    fn count(&mut self, f: impl Fn(&ArchitectureView, &gpui::App) -> usize) -> usize {
        let view = self.view.clone();
        self.window.update(|_, cx| f(view.read(cx), cx))
    }

    /// The dots the last paint drew (their centres) and whether the dots hold their timer.
    fn dots(&mut self) -> (Vec<(f32, f32)>, bool) {
        let view = self.view.clone();
        self.window.update(|_, cx| {
            let dots = view.read(cx).dots().read(cx);
            (
                dots.painted().iter().map(|d| (d.x, d.y)).collect(),
                dots.holds_timer(),
            )
        })
    }

    /// Asserts that every card of the layout is drawn at its rectangle times `zoom`.
    fn assert_cards_at(&mut self, zoom: f64) {
        let layout = self.layout();
        let canvas = self.bounds("arch-canvas");
        let view = self.view.clone();
        let (ox, oy) = self
            .window
            .update(|_, cx| view.read(cx).diagram().read(cx).drawn_offset());
        for n in &layout.nodes {
            let b = self.bounds(&format!("arch-card-{}", n.key));
            #[expect(clippy::cast_possible_truncation, reason = "canvas coordinates")]
            let want = (
                f32::from(canvas.origin.x) + ox + (n.rect.x * zoom) as f32,
                f32::from(canvas.origin.y) + oy + (n.rect.y * zoom) as f32,
                (n.rect.w * zoom) as f32,
                (n.rect.h * zoom) as f32,
            );
            let got = (
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            );
            assert!(
                (got.0 - want.0).abs() < 0.6
                    && (got.1 - want.1).abs() < 0.6
                    && (got.2 - want.2).abs() < 0.6
                    && (got.3 - want.3).abs() < 0.6,
                "card {} at {got:?}, want {want:?}",
                n.key
            );
        }
    }

    fn drawn_offset(&mut self) -> (f32, f32) {
        let view = self.view.clone();
        self.window
            .update(|_, cx| view.read(cx).diagram().read(cx).drawn_offset())
    }

    fn first_drawn(&mut self) -> Option<(f64, (f32, f32))> {
        let view = self.view.clone();
        self.window
            .update(|_, cx| view.read(cx).diagram().read(cx).first_drawn())
    }

    fn canvas_size(&mut self) -> (f32, f32) {
        let c = self.bounds("arch-canvas");
        (f32::from(c.size.width), f32::from(c.size.height))
    }

    /// The zoom and the offset the view's fit gives the shown layout on the canvas, with the
    /// zoom's floor `floor`: the mock's `fitView`, fitted again above the corner controls when
    /// a card would come near them.
    fn fit_of(&mut self, floor: f64) -> (f64, (f32, f32)) {
        let layout = self.layout();
        let size = self.canvas_size();
        let zoom = plain_fit(&layout, size, floor);
        let at = place_of(&layout, zoom, size);
        if !self.gives_way(&layout, zoom, at) {
            return (zoom, at);
        }
        let rest = self.above_corner();
        let zoom = plain_fit(&layout, rest, floor);
        (zoom, place_of(&layout, zoom, rest))
    }

    /// Where the shown layout at a zoom the user chose stands: centred, or centred above the
    /// corner controls when a card would come near them.
    fn place_clear(&mut self, zoom: f64) -> (f32, f32) {
        let layout = self.layout();
        let at = place_of(&layout, zoom, self.canvas_size());
        if self.gives_way(&layout, zoom, at) {
            let rest = self.above_corner();
            place_of(&layout, zoom, rest)
        } else {
            at
        }
    }

    /// The corner controls' rectangle on the canvas (left, top, right, bottom), grown by what a
    /// fit keeps clear around them.
    fn corner_clear(&mut self) -> (f32, f32, f32, f32) {
        let c = self.bounds("arch-canvas");
        let z = self.bounds("arch-zoom");
        let (l, t) = (
            f32::from(z.origin.x - c.origin.x),
            f32::from(z.origin.y - c.origin.y),
        );
        (
            l - CORNER_CLEAR,
            t - CORNER_CLEAR,
            l + f32::from(z.size.width) + CORNER_CLEAR,
            t + f32::from(z.size.height) + CORNER_CLEAR,
        )
    }

    /// The canvas less the strip at its bottom that the corner controls take.
    fn above_corner(&mut self) -> (f32, f32) {
        let (w, h) = self.canvas_size();
        let z = self.bounds("arch-zoom");
        (w, h - f32::from(z.size.height) - 2.0 * CORNER_INSET)
    }

    /// Whether `layout` at `zoom` and `at` fits the canvas whole and a card comes near the
    /// corner controls.
    fn gives_way(&mut self, layout: &ArchLayout, zoom: f64, at: (f32, f32)) -> bool {
        let (cw, ch) = self.canvas_size();
        #[expect(clippy::cast_possible_truncation, reason = "canvas coordinates")]
        let at_zoom = |v: f64| (v * zoom) as f32;
        if at_zoom(layout.width) > cw || at_zoom(layout.height) > ch {
            return false;
        }
        let clear = self.corner_clear();
        layout.nodes.iter().any(|n| {
            let left = at.0 + at_zoom(n.rect.x);
            let top = at.1 + at_zoom(n.rect.y);
            let right = left + at_zoom(n.rect.w);
            let bottom = top + at_zoom(n.rect.h);
            left < clear.2 && clear.0 < right && top < clear.3 && clear.1 < bottom
        })
    }

    /// The parts whose drawn cards share some area with the corner controls.
    fn under_corner(&mut self) -> Vec<String> {
        let corner = self.bounds("arch-zoom");
        let mut out = Vec::new();
        for n in &self.layout().nodes {
            let b = self.bounds(&format!("arch-card-{}", n.key));
            if b.intersects(&corner) {
                out.push(format!("{} at {b:?}", n.title));
            }
        }
        out
    }

    /// The font size a marker `<prefix>-font-<size>` of an element says, if one is drawn.
    fn font_of(&mut self, prefix: &str) -> String {
        for tenth in 0..400 {
            let size = format!("{:.2}", f64::from(tenth) / 20.0);
            if self.has(&format!("{prefix}-font-{size}")) {
                return size;
            }
        }
        panic!("no font marker of {prefix}")
    }

    /// Asserts that the picture is drawn at `zoom` and `offset`.
    fn assert_drawn(&mut self, (zoom, offset): (f64, (f32, f32)), what: &str) {
        let got = (self.drawn_zoom(), self.drawn_offset());
        assert!(
            (got.0 - zoom).abs() < 1e-6
                && (got.1.0 - offset.0).abs() < 0.01
                && (got.1.1 - offset.1).abs() < 0.01,
            "{what}: drawn at {got:?}, want {:?}",
            (zoom, offset)
        );
    }

    /// Asserts that every card of the layout lies inside the canvas.
    fn assert_cards_inside(&mut self, what: &str) {
        let canvas = self.bounds("arch-canvas");
        for n in &self.layout().nodes {
            let b = self.bounds(&format!("arch-card-{}", n.key));
            assert!(
                inside(b, canvas),
                "{what}: {} at {b:?} is not inside the canvas {canvas:?}",
                n.title
            );
        }
    }

    fn user_moved(&mut self) -> bool {
        let view = self.view.clone();
        self.window
            .update(|_, cx| view.read(cx).diagram().read(cx).user_moved())
    }

    fn resize(&mut self, w: f32, h: f32) {
        self.window.simulate_resize(size(px(w), px(h)));
        self.settle();
    }

    /// A point of the canvas no card or label covers: its top left corner.
    fn empty_spot(&mut self) -> Point<Pixels> {
        let c = self.bounds("arch-canvas");
        // Clear of the outline's divider, which reacts a few pixels into the canvas.
        point(c.origin.x + px(6.0), c.origin.y + px(3.0))
    }

    /// A drag with the left button from `from` by `by`, released at `to` (where the pointer
    /// ends up, or a card that moved under it).
    fn drag(&mut self, from: Point<Pixels>, by: (f32, f32), release: Option<Point<Pixels>>) {
        let m = Modifiers::none();
        self.window.simulate_mouse_down(from, MouseButton::Left, m);
        let at = point(from.x + px(by.0), from.y + px(by.1));
        self.window
            .simulate_mouse_move(at, Some(MouseButton::Left), m);
        self.settle();
        let up = release.unwrap_or(at);
        self.window.simulate_mouse_up(up, MouseButton::Left, m);
        self.settle();
    }

    /// The width a card of `key` is drawn at.
    fn card_width(&mut self, key: &str) -> f32 {
        f32::from(self.bounds(&format!("arch-card-{key}")).size.width)
    }
}

/// Where a picture of `layout` at `zoom` stands on a canvas of `size` (the mock's `fitView`):
/// centred on each axis, or 8 px from the edge where it is larger than the canvas.
fn place_of(layout: &ArchLayout, zoom: f64, (w, h): (f32, f32)) -> (f32, f32) {
    #[expect(clippy::cast_possible_truncation, reason = "a picture's size")]
    let (pw, ph) = ((layout.width * zoom) as f32, (layout.height * zoom) as f32);
    (
        if pw > w { FIT_EDGE } else { (w - pw) / 2.0 },
        if ph > h { FIT_EDGE } else { (h - ph) / 2.0 },
    )
}

/// The zoom of the mock's `fitView` for `layout` on a canvas of `size` with the floor `floor`.
fn plain_fit(layout: &ArchLayout, (w, h): (f32, f32), floor: f64) -> f64 {
    let zoom = (f64::from(w) / layout.width)
        .min(f64::from(h) / layout.height)
        .clamp(floor, FIT_MAX);
    ((zoom * 100.0 + 1e-9).floor() / 100.0).max(floor)
}

/// `b` lies inside `outer` (within 0.6 px).
fn inside(b: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    let tol = px(0.6);
    b.origin.x >= outer.origin.x - tol
        && b.origin.y >= outer.origin.y - tol
        && b.origin.x + b.size.width <= outer.origin.x + outer.size.width + tol
        && b.origin.y + b.size.height <= outer.origin.y + outer.size.height + tol
}

fn near_f(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.6
}

fn near(a: Pixels, b: f32) -> bool {
    (f32::from(a) - b).abs() < 0.6
}

// ------------------------------------------------------------------ whole-view states

#[gpui::test]
fn reading_shows_its_phase_and_stop_and_the_first_time_card_reads_again(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    bridge.lock().architecture.hold_discoveries = true;
    let mut w = shop_with(cx, Arc::clone(&bridge));
    assert!(matches!(w.v().status, ArchStatus::Loading { .. }));
    assert!(w.has("arch-reading"));
    assert!(w.has("arch-phase:Listing files…"));
    w.click("button-arch-stop");
    assert_eq!(w.v().status, ArchStatus::Idle);
    assert!(w.has("arch-first"));
    assert!(!w.has("arch-reading"));
    let calls = bridge.lock().architecture.discover_calls.len();
    w.click("button-arch-read");
    assert_eq!(bridge.lock().architecture.discover_calls.len(), calls + 1);
    assert!(w.has("arch-reading"));
    bridge.release_discovery(1);
    w.settle();
    assert_eq!(w.v().status, ArchStatus::Ready);
    assert!(w.has("tab-arch-tab-overview"));
    assert!(w.has("arch-overview"));
}

#[gpui::test]
fn a_failed_read_says_why_and_tries_again(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    bridge.lock().architecture.discoveries.insert(
        SHOP.to_owned(),
        Err(bridge_error("Io", "permission denied")),
    );
    let mut w = shop_with(cx, Arc::clone(&bridge));
    assert!(matches!(w.v().status, ArchStatus::Failed(_)));
    assert!(w.has("arch-failed-text:Could not read this folder: permission denied"));
    let calls = bridge.lock().architecture.discover_calls.len();
    bridge.lock().architecture.discoveries.remove(SHOP);
    w.click("button-arch-retry");
    assert_eq!(bridge.lock().architecture.discover_calls.len(), calls + 1);
    assert_eq!(w.v().status, ArchStatus::Ready);
    assert!(!w.has("arch-failed"));
}

#[gpui::test]
fn a_folder_with_nothing_recognisable_says_so(cx: &mut TestAppContext) {
    let mut m = demo_model();
    m.actors.clear();
    m.externals.clear();
    m.containers.clear();
    m.components.clear();
    m.entities.clear();
    m.relations.clear();
    m.environments.clear();
    m.pipelines.clear();
    m.flows.clear();
    m.config.clear();
    m.notes.clear();
    let mut w = shop(cx, Some(found(m)));
    assert!(w.has("arch-nothing"));
    assert!(!w.has("arch-head"));
}

#[gpui::test]
fn the_lines_under_the_head_show_the_cuts_the_newer_file_and_stale(cx: &mut TestAppContext) {
    let mut m = demo_model();
    m.coverage.cuts = vec![Cut {
        limit: Arc::from("files read"),
        detail: Arc::from("5000 files is the limit (1240 were left out)"),
    }];
    let mut w = shop(
        cx,
        Some(ArchDiscovery {
            saved: SavedFile::Newer,
            ..found(m)
        }),
    );
    let cuts = cuts_text(&w.v().model.unwrap()).unwrap();
    assert!(w.has(&format!("arch-cuts:{cuts}")));
    assert!(w.has(&format!("arch-newer:{NEWER_TEXT}")));
    // Save is disabled while the saved file is from a newer Gitaverse.
    let saves = w.bridge().lock().architecture.saves.len();
    w.click("button-arch-save");
    assert_eq!(w.bridge().lock().architecture.saves.len(), saves);
    w.store.set_arch_diagram(Diagram::Containers);
    w.settle();
    w.click("button-arch-cuts-details");
    assert_eq!(w.v().diagram, Diagram::Overview);
    assert!(w.has("arch-overview-coverage"));
    w.click("icon-button-arch-cuts-dismiss");
    assert!(w.v().cuts_dismissed);
    assert!(!w.has(&format!("arch-cuts:{cuts}")));
    w.store.update(|s| {
        if let Some(v) = s.architecture.views.get_mut(SHOP) {
            v.stale = true;
        }
        true
    });
    w.settle();
    assert!(w.has(&format!("arch-stale:{STALE_TEXT}")));
    let calls = w.bridge().lock().architecture.discover_calls.len();
    w.click("button-arch-stale-refresh");
    assert_eq!(
        w.bridge().lock().architecture.discover_calls.len(),
        calls + 1
    );
}

#[gpui::test]
fn a_saved_file_that_cannot_be_read_says_saving_replaces_it(cx: &mut TestAppContext) {
    let mut w = shop(
        cx,
        Some(ArchDiscovery {
            saved: SavedFile::Invalid,
            ..found(demo_model())
        }),
    );
    assert!(w.has(&format!("arch-invalid:{INVALID_TEXT}")));
    assert!(
        w.has("arch-save-dot"),
        "the model differs from the saved file"
    );
    let saves = w.bridge().lock().architecture.saves.len();
    w.click("button-arch-save");
    assert_eq!(
        w.bridge().lock().architecture.saves.len(),
        saves + 1,
        "Save stays enabled"
    );
}

#[gpui::test]
fn save_and_export_call_their_actions(cx: &mut TestAppContext) {
    let mut w = shop(cx, None);
    w.click("button-arch-save");
    assert_eq!(w.bridge().lock().architecture.saves.len(), 1);
    assert_eq!(w.bridge().lock().architecture.saves[0].0, SHOP);
    w.click("button-arch-export");
    assert!(w.v().export.is_some(), "Export opens its dialog");
    assert_eq!(w.bridge().lock().architecture.previews.len(), 1);
}

// ------------------------------------------------------------------ the tabs and the canvas

#[gpui::test]
fn the_tabs_switch_diagrams_and_draw_every_part_at_its_rectangle(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    assert!(w.has("arch-overview"));
    let mut tones: BTreeSet<Tone> = BTreeSet::new();
    for d in Diagram::ALL.into_iter().filter(|d| is_canvas(*d)) {
        w.click(&format!("tab-arch-tab-{}", d.name()));
        assert_eq!(w.v().diagram, d);
        assert!(w.has(&format!("tab-selected-arch-tab-{}", d.name())));
        assert!(w.has("arch-canvas"), "{d:?} draws a canvas");
        let layout = w.layout();
        assert!(!layout.nodes.is_empty(), "the demo draws {d:?}");
        // The diagram opens fitted: drawn at the state's zoom, whatever it is.
        let z = w.drawn_zoom();
        assert!(
            (z - w.v().zoom).abs() < 1e-9,
            "{d:?}: the state has the drawn zoom"
        );
        w.assert_cards_at(z);
        for n in &layout.nodes {
            assert!(
                w.has(&format!("arch-card-{}-tone-{}", n.key, n.tone.name())),
                "the card of {} carries its tone",
                n.key
            );
            assert!(
                IconName::from_name(n.icon).is_some(),
                "the icon {} resolves",
                n.icon
            );
            tones.insert(n.tone);
        }
        w.store.set_arch_zoom(0.8);
        w.settle();
        w.assert_cards_at(0.8);
        w.store.set_arch_zoom(1.0);
        w.settle();
    }
    for tone in Tone::KINDS {
        assert!(tones.contains(&tone), "the demo shows {tone:?}");
    }
    for name in gitaverse_ui_model::architecture::ICONS {
        assert!(
            IconName::from_name(name).is_some(),
            "the icon {name} resolves"
        );
    }
    w.click("tab-arch-tab-flows");
    assert!(w.has("arch-flows"));
    w.click("tab-arch-tab-overview");
    assert!(w.has("arch-overview"));
}

#[gpui::test]
fn an_empty_diagram_shows_its_placeholder(cx: &mut TestAppContext) {
    let mut m = demo_model();
    m.entities.clear();
    m.relations
        .retain(|r| r.from.kind() != ElementKind::Entity && r.to.kind() != ElementKind::Entity);
    let mut w = shop(cx, Some(found(m)));
    w.click("tab-arch-tab-data");
    let text = w
        .v()
        .layout
        .and_then(|l| l.placeholder.clone())
        .unwrap_or_else(|| placeholder_text(Diagram::Data).to_owned());
    assert!(w.has(&format!("arch-placeholder:{text}")));
    assert!(!w.has("arch-canvas"));
}

// ------------------------------------------------------------------ selection and evidence

#[gpui::test]
fn a_click_selects_a_part_and_details_show_its_evidence(cx: &mut TestAppContext) {
    let mut w = shop(cx, None);
    let copied = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&copied);
    let _hooks = w.store.register_view(ViewHooks {
        copy_text: Some(Arc::new(move |t: &str| {
            sink.lock().unwrap().push(t.to_owned());
        })),
        ..ViewHooks::default()
    });
    w.click("tab-arch-tab-containers");
    assert!(w.has("arch-details-hint"));
    let api = w.part("api");
    let api_id = w.id_of("api");
    w.click(&format!("arch-card-{api}"));
    assert_eq!(w.v().selection, Some(api_id.clone()));
    assert!(w.has(&format!("arch-card-{api}-selected")));
    assert!(w.has("arch-details-name:api"));
    assert!(!w.has("arch-details-hint"));
    let model = w.v().model.unwrap();
    let d = gitaverse_ui_model::architecture::details(&model, None, &api_id).unwrap();
    assert!(!d.evidence.is_empty());
    assert!(w.has("arch-evidence-0"));
    // The first row is open at once: its lines were asked for and are drawn.
    assert_eq!(w.bridge().lock().architecture.excerpts.len(), 1);
    assert!(w.has("arch-excerpt-lines-0"), "the excerpt shows its lines");
    // A click closes it; a second click opens it again without a new read.
    w.click("arch-evidence-0");
    assert!(!w.has("arch-excerpt-lines-0"), "a click closes the row");
    w.click("arch-evidence-0");
    assert!(w.has("arch-excerpt-lines-0"));
    assert_eq!(w.bridge().lock().architecture.excerpts.len(), 1);
    w.click("button-arch-copy-0");
    let want = gitaverse_ui_model::architecture::evidence_copy_text(
        &gitaverse_ui_model::architecture::evidence_of(&model, &api_id)[0],
    );
    assert_eq!(*copied.lock().unwrap(), [want]);
    // A relation row selects the other part; its label selects the relation.
    let r = d.relations.first().cloned().expect("api has relations");
    w.click_start(&format!("arch-relation-{}", r.id));
    assert_eq!(w.v().selection, Some(r.other.clone()));
    let back = gitaverse_ui_model::architecture::details(&model, None, &r.other)
        .unwrap()
        .relations
        .into_iter()
        .find(|x| x.other == api_id)
        .expect("the relation back to api");
    w.click(&format!("arch-relation-label-{}", back.id));
    assert_eq!(w.v().selection, Some(back.id.clone()));
}

#[gpui::test]
fn the_demo_shows_the_cited_lines(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let api = w.part("api");
    w.click(&format!("arch-card-{api}"));
    let model = w.v().model.unwrap();
    let first = &gitaverse_ui_model::architecture::evidence_of(&model, &w.id_of("api"))[0];
    let span = first.lines.expect("the first evidence cites lines");
    assert!(w.has("arch-excerpt-lines-0"), "the excerpt shows its lines");
    for n in span.start..span.start + span.lines {
        assert!(
            w.has(&format!("arch-excerpt-line-0-{n}-cited")),
            "line {n} is cited"
        );
    }
    assert!(!w.has(&format!(
        "arch-excerpt-failed-0:{}",
        gitaverse_ui_model::architecture::DEMO_EXCERPT_TEXT
    )));
    assert!(
        !w.has("button-arch-open-0"),
        "the demo has no folder to open a file in"
    );
}

// ------------------------------------------------------------------ hover and its fade

#[gpui::test]
fn hovering_a_part_lights_its_neighbours_and_lays_nothing_out(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let layout = w.layout();
    let api = w.part("api");
    let i = layout.node_by_key(&api).unwrap();
    w.hover(&format!("arch-card-{api}"));
    assert_eq!(w.v().hover, Some(w.id_of("api")));
    let mut stepped = 0;
    for (j, n) in layout.nodes.iter().enumerate() {
        let lit = j == i || layout.neighbours[i].contains(&j);
        stepped += usize::from(!lit);
        let word = if lit { "lit" } else { "stepped" };
        assert!(
            w.has(&format!("arch-card-{}-{word}", n.key)),
            "{} is {word}",
            n.key
        );
    }
    assert!(stepped > 0, "some part steps back");
    w.leave();
    assert_eq!(w.v().hover, None);
    for n in &layout.nodes {
        assert!(w.has(&format!("arch-card-{}-normal", n.key)));
    }
    let layouts = w.store.arch_layouts_built();
    let paths = w.count(ArchitectureView::paths_built);
    for _ in 0..20 {
        for n in &layout.nodes {
            w.hover(&format!("arch-card-{}", n.key));
        }
        w.leave();
    }
    assert_eq!(w.store.arch_layouts_built(), layouts);
    assert_eq!(w.count(ArchitectureView::paths_built), paths);
}

#[gpui::test]
fn a_change_of_highlight_fades_on_the_same_card(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let layout = w.layout();
    let api = w.part("api");
    let i = layout.node_by_key(&api).unwrap();
    let far = layout
        .nodes
        .iter()
        .enumerate()
        .find(|(j, _)| *j != i && !layout.neighbours[i].contains(j))
        .map(|(_, n)| n.key.clone())
        .expect("a part that steps back");
    let card = format!("arch-card-{far}");
    let before = w.bounds(&card);
    w.hover(&format!("arch-card-{api}"));
    assert!(
        (w.opacity(&far) - 1.0).abs() < 1e-3,
        "the fade starts from the screen"
    );
    w.advance(u64::from(HIGHLIGHT_MS / 2));
    w.next_frame();
    let mid = w.opacity(&far);
    assert!(mid < 1.0 && mid > NODE_STEPPED, "half-way: {mid}");
    assert_eq!(w.bounds(&card), before, "the same card, in the same place");
    w.advance(u64::from(HIGHLIGHT_MS));
    w.next_frame();
    assert!((w.opacity(&far) - NODE_STEPPED).abs() < 1e-3);
    assert!(w.has(&format!("{card}-opacity-{NODE_STEPPED:.2}")));
    assert_eq!(w.bounds(&card), before);
    // With the Motion chip off the end state is drawn in the same frame.
    w.leave();
    w.click("chip-arch-motion");
    assert!(!w.v().motion);
    assert!((w.opacity(&far) - 1.0).abs() < 1e-3);
    w.hover(&format!("arch-card-{api}"));
    assert!((w.opacity(&far) - NODE_STEPPED).abs() < 1e-3);
}

// ------------------------------------------------------------------ the legend

#[gpui::test]
fn the_legend_lists_the_kinds_and_lights_them_over_a_selection(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let layout = w.layout();
    let present: BTreeSet<Tone> = layout.nodes.iter().map(|n| n.tone).collect();
    for tone in Tone::KINDS {
        assert_eq!(
            w.has(&format!("arch-legend-{}", tone.name())),
            present.contains(&tone),
            "the legend lists {tone:?} only when drawn"
        );
    }
    let api = w.part("api");
    w.click(&format!("arch-card-{api}"));
    assert!(w.v().selection.is_some());
    w.hover("arch-legend-database");
    assert_eq!(w.v().legend_hover, Some(LegendKey::Tone(Tone::Database)));
    for n in &layout.nodes {
        let word = if n.tone == Tone::Database {
            "lit"
        } else {
            "stepped"
        };
        assert!(w.has(&format!("arch-card-{}-{word}", n.key)), "{}", n.key);
    }
    w.leave();
    assert_eq!(w.v().legend_hover, None);
    w.click("button-arch-legend-toggle");
    assert!(!w.v().legend_open);
    assert!(!w.has("arch-legend-database"));
    w.click("button-arch-legend-toggle");
    assert!(w.has("arch-legend-database"));
}

// ------------------------------------------------------------------ motion

#[gpui::test]
fn dots_run_along_the_links_while_motion_is_on(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let (dots, timer) = w.dots();
    assert!(
        !dots.is_empty(),
        "dots run on the demo's Containers diagram"
    );
    assert!(timer, "the dots keep their timer");
    assert!(w.has(&format!("arch-dots-count-{}", dots.len())));
    w.advance_both(200);
    let (later, _) = w.dots();
    assert_ne!(dots, later, "a mark moved");
    w.click("chip-arch-motion");
    let (dots, timer) = w.dots();
    assert!(dots.is_empty());
    assert!(!timer);
    assert!(w.has("arch-dots-count-0"));
}

#[gpui::test]
fn reduced_motion_paints_no_dot_and_moves_nothing(cx: &mut TestAppContext) {
    let mut w = shop(cx, Some(found(with_components(30))));
    w.click("tab-arch-tab-components");
    w.window.update(|_, cx| cx.set_reduce_motion(true));
    w.store.set_reduce_motion(true);
    w.settle();
    let (dots, timer) = w.dots();
    assert!(dots.is_empty());
    assert!(!timer);
    // The Motion chip is off and disabled: a click turns nothing on.
    w.click("chip-arch-motion");
    let (dots, timer) = w.dots();
    assert!(
        dots.is_empty() && !timer,
        "the disabled chip changed nothing"
    );
    let group = w
        .layout()
        .nodes
        .iter()
        .find(|n| n.shape == Shape::Group)
        .map(|n| n.key.clone())
        .expect("a group node");
    w.click(&format!("arch-card-{group}"));
    assert!(w.v().expanded_groups.contains(&group));
    assert!(w.v().transition.is_none(), "no transition");
    w.assert_cards_at(w.v().zoom);
}

#[gpui::test]
fn a_tick_renders_only_the_dots_and_an_idle_diagram_rests(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let outline = w.count(ArchitectureView::outline_renders);
    let diagram = w.count(ArchitectureView::diagram_renders);
    let details = w.count(ArchitectureView::details_renders);
    let dots = w.count(ArchitectureView::dots_renders);
    for _ in 0..10 {
        w.window
            .executor()
            .advance_clock(Duration::from_millis(u64::from(1_000 / 30_u32) + 1));
        w.settle();
    }
    assert!(w.count(ArchitectureView::dots_renders) >= dots + 10);
    assert_eq!(w.count(ArchitectureView::outline_renders), outline);
    assert_eq!(w.count(ArchitectureView::diagram_renders), diagram);
    assert_eq!(w.count(ArchitectureView::details_renders), details);
    w.advance_both(u64::from(gitaverse_ui_model::architecture::FLOW_REST_MS) + 100);
    let (marks, timer) = w.dots();
    assert!(marks.is_empty(), "the dots rest");
    assert!(!timer, "no timer runs");
    let api = w.part("api");
    w.hover(&format!("arch-card-{api}"));
    let (marks, timer) = w.dots();
    assert!(!marks.is_empty(), "a touch brings them back");
    assert!(timer);
}

// ------------------------------------------------------------------ the glide

#[gpui::test]
fn fit_and_the_zoom_keys_glide_and_a_wheel_zoom_ends_a_glide(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    // The diagram opened fitted; at 100 % Fit has somewhere to go.
    w.store.set_arch_zoom(1.0);
    w.settle();
    w.focus_canvas();
    let z0 = w.v().zoom;
    w.keys("0");
    let z1 = w.v().zoom;
    assert!(
        (z1 - z0).abs() > 1e-6,
        "Fit puts its zoom into the state at once"
    );
    assert!(
        (w.drawn_zoom() - z0).abs() < 1e-6,
        "the glide starts where it was"
    );
    w.advance(u64::from(GLIDE_MS / 2));
    w.next_frame();
    let mid = w.drawn_zoom();
    assert!(mid > z0.min(z1) && mid < z0.max(z1), "half-way: {mid}");
    w.advance(u64::from(GLIDE_MS));
    w.next_frame();
    assert!((w.drawn_zoom() - z1).abs() < 1e-6);
    let api = w.part("api");
    #[expect(clippy::cast_possible_truncation, reason = "a card's width")]
    let want = (gitaverse_ui_model::architecture::CARD_W * z1) as f32;
    assert!((w.card_width(&api) - want).abs() < 0.6);
    // `+` twice adds two steps to the state's zoom.
    w.keys("+");
    w.keys("+");
    let step = gitaverse_ui_model::ARCH_ZOOM_STEP;
    assert!((w.v().zoom - (z1 + 2.0 * step)).abs() < 1e-6);
    // A wheel zoom during a glide ends it.
    let view = w.view.clone();
    assert!(
        w.window
            .update(|_, cx| view.read(cx).diagram().read(cx).gliding())
    );
    let centre = w.bounds("arch-canvas").center();
    w.window.simulate_event(ScrollWheelEvent {
        position: centre,
        delta: ScrollDelta::Pixels(point(px(0.0), px(10.0))),
        modifiers: Modifiers::control(),
        touch_phase: TouchPhase::Moved,
    });
    w.settle();
    assert!(
        !w.window
            .update(|_, cx| view.read(cx).diagram().read(cx).gliding())
    );
    assert!((w.drawn_zoom() - w.v().zoom).abs() < 1e-6);
    // With the Motion chip off the cards are at the new zoom in the same frame.
    w.click("chip-arch-motion");
    w.focus_canvas();
    w.keys("1");
    assert!((w.v().zoom - 1.0).abs() < 1e-6);
    assert!((w.drawn_zoom() - 1.0).abs() < 1e-6);
    w.assert_cards_at(1.0);
}

// ------------------------------------------------------------------ a transition

#[gpui::test]
fn opening_a_group_node_moves_the_cards_through_a_transition(cx: &mut TestAppContext) {
    let mut w = shop(cx, Some(found(with_components(30))));
    w.click("tab-arch-tab-components");
    let layout = w.layout();
    let group = layout
        .nodes
        .iter()
        .find(|n| n.shape == Shape::Group)
        .map(|n| n.key.clone())
        .expect("a group node");
    assert!(w.has(&format!("arch-layer-{}", layout.groups[0].key)));
    w.click(&format!("arch-card-{group}"));
    let t = w.v().transition.expect("a transition");
    let frame = gitaverse_ui_model::architecture::arch_frame(&t, w.store.now_ms());
    let canvas = w.bounds("arch-canvas");
    let view = w.view.clone();
    let (ox, oy) = w
        .window
        .update(|_, cx| view.read(cx).diagram().read(cx).drawn_offset());
    let zoom = w.v().zoom;
    for nf in &frame.nodes {
        let key = match nf.node {
            gitaverse_ui_model::architecture::FrameRef::To(j) => t.to.nodes[j].key.clone(),
            gitaverse_ui_model::architecture::FrameRef::From(i) => t.from.nodes[i].key.clone(),
        };
        let b = w.bounds(&format!("arch-card-{key}"));
        #[expect(clippy::cast_possible_truncation, reason = "canvas coordinates")]
        let want = (
            f32::from(canvas.origin.x) + ox + (nf.rect.x * zoom) as f32,
            f32::from(canvas.origin.y) + oy + (nf.rect.y * zoom) as f32,
        );
        assert!(
            (f32::from(b.origin.x) - want.0).abs() < 0.6
                && (f32::from(b.origin.y) - want.1).abs() < 0.6,
            "{key} at the frame's place"
        );
    }
    w.advance(u64::from(TRANSITION_MS));
    assert!(w.v().transition.is_none(), "the store's timer ended it");
    w.next_frame();
    w.assert_cards_at(zoom);
}

// ------------------------------------------------------------------ the outline

#[gpui::test]
fn the_outline_filters_selects_and_moves_with_its_keys(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let all = w.count(|v, cx| v.outline().read(cx).row_count());
    assert!(all > 0);
    let redis = w
        .v()
        .model
        .unwrap()
        .containers
        .iter()
        .find(|c| &*c.name == "Redis")
        .map(|c| c.id.clone())
        .expect("the demo's redis");
    w.click("arch-outline-filter");
    w.window.simulate_input("redis");
    w.settle();
    assert_eq!(w.v().filter, "redis");
    let some = w.count(|v, cx| v.outline().read(cx).row_count());
    assert!(some < all, "the filter narrows the rows");
    w.click(&format!("arch-outline-{redis}"));
    assert_eq!(w.v().selection, Some(redis.clone()));
    w.store.set_arch_filter("");
    w.settle();
    w.focus_outline();
    w.keys("home");
    let first = w.count(|v, cx| usize::from(v.outline().read(cx).active().is_some()));
    assert_eq!(first, 1);
    let active = |w: &mut Win<'_>| {
        let view = w.view.clone();
        w.window
            .update(|_, cx| view.read(cx).outline().read(cx).active().map(str::to_owned))
    };
    assert_eq!(active(&mut w).as_deref(), Some("section:Services"));
    w.keys("down");
    let item = active(&mut w).unwrap();
    assert!(!item.starts_with("section:"));
    assert_eq!(
        w.v().hover.map(|h| h.to_string()),
        Some(item.clone()),
        "the outline's row lights its part while it has the focus"
    );
    w.keys("left");
    assert_eq!(active(&mut w).as_deref(), Some("section:Services"));
    w.keys("left");
    assert!(w.v().collapsed.contains("Services"));
    w.keys("right");
    assert!(!w.v().collapsed.contains("Services"));
    w.keys("end");
    assert_ne!(active(&mut w).as_deref(), Some("section:Services"));
}

#[gpui::test]
fn an_outline_row_of_another_diagram_names_it(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let model = w.v().model.unwrap();
    let entity = model.entities.first().cloned().unwrap();
    // Filtered to the entity, so that its row is on screen.
    w.store.set_arch_filter(&entity.name);
    w.settle();
    let tip = gitaverse_ui_model::architecture::drawn_in_text(Diagram::Data);
    assert!(w.has(&format!("arch-outline-tip-{}-{tip}", entity.id)));
    let api = w.id_of("api");
    w.store.set_arch_filter("");
    w.settle();
    assert!(
        !w.has(&format!(
            "arch-outline-tip-{api}-{}",
            gitaverse_ui_model::architecture::drawn_in_text(Diagram::Containers)
        )),
        "a part the diagram draws has no such tooltip"
    );
}

// ------------------------------------------------------------------ the canvas keys

#[gpui::test]
fn the_canvas_keys_move_select_clear_and_zoom(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let layout = w.layout();
    // Nothing highlighted: no label. The Labels chip shows every link's label.
    for e in layout.edges.iter().filter(|e| !e.label.is_empty()) {
        assert!(!w.has(&format!("arch-label-{}", e.key)));
    }
    w.click("chip-arch-labels");
    assert!(w.v().labels_always);
    for e in layout.edges.iter().filter(|e| !e.label.is_empty()) {
        assert!(w.has(&format!("arch-label-{}", e.key)), "{}", e.key);
    }
    w.click("chip-arch-labels");
    assert!(!w.v().labels_always);
    w.focus_canvas();
    assert!(w.v().canvas_focus);
    w.keys("down");
    let first = w.v().cursor.expect("a keyboard part");
    assert!(layout.node_of(&first).is_some());
    for key in [
        "right", "down", "down", "left", "up", "right", "right", "end", "home",
    ] {
        w.keys(key);
        let c = w.v().cursor.expect("a keyboard part");
        assert!(layout.node_of(&c).is_some(), "{key} lands on a drawn part");
    }
    let c = w.v().cursor.unwrap();
    let key = layout.nodes[layout.node_of(&c).unwrap()].key.clone();
    assert!(
        w.has(&format!("arch-card-{key}-lit")),
        "the keyboard's part lights up"
    );
    w.keys("enter");
    assert_eq!(w.v().selection, Some(c));
    w.keys("escape");
    assert_eq!(w.v().selection, None);
    // Zoom keys, without motion so that the state and the picture agree at once.
    w.click("chip-arch-motion");
    w.focus_canvas();
    // The diagram opened fitted: `1` is 100 %, and the steps go from there.
    w.keys("1");
    assert!((w.v().zoom - 1.0).abs() < 1e-6);
    w.keys("+");
    assert!((w.v().zoom - 1.1).abs() < 1e-6);
    w.keys("-");
    assert!((w.v().zoom - 1.0).abs() < 1e-6);
    w.keys("0");
    assert!((w.v().zoom - 1.0).abs() > 1e-6, "Fit");
    assert!((w.drawn_zoom() - w.v().zoom).abs() < 1e-6);
    w.keys("1");
    assert!((w.v().zoom - 1.0).abs() < 1e-6);
}

#[gpui::test]
fn the_of_menu_chooses_the_container_of_the_components(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Components);
    w.click("button-arch-of");
    assert_eq!(
        w.v().menu,
        Some(gitaverse_ui_model::architecture::ArchMenu::Of)
    );
    assert!(w.has("arch-of-menu"));
    let model = w.v().model.unwrap();
    let c = model
        .containers
        .iter()
        .find(|c| {
            model
                .components
                .iter()
                .any(|m| m.containers.contains(&c.id))
        })
        .map(|c| c.id.clone())
        .unwrap();
    w.click(&format!("menu-item-arch-of-{c}"));
    assert_eq!(w.v().focus_container, Some(c));
    assert_eq!(w.v().menu, None);
    w.click("chip-arch-tests-dev");
    assert!(w.v().show_dev);
}

#[gpui::test]
fn the_environment_segments_choose_an_environment(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let model = w.v().model.unwrap();
    let env = model.environments.first().cloned().unwrap();
    w.click(&format!("seg-arch-env-{}", env.name));
    assert_eq!(w.v().environment, Some(env.id.clone()));
    w.click("seg-arch-env-all");
    assert_eq!(w.v().environment, None);
}

// ------------------------------------------------------------------ limits

#[gpui::test]
fn a_large_model_draws_at_most_80_parts_and_says_what_is_left_out(cx: &mut TestAppContext) {
    let mut w = shop(cx, Some(found(with_containers(500))));
    w.click("tab-arch-tab-containers");
    let layout = w.layout();
    assert!(layout.nodes.len() <= MAX_PARTS);
    let text = left_out_text(&layout).expect("parts are left out");
    assert!(w.has(&format!("arch-left-out:{text}")));
    let drawn = layout
        .nodes
        .iter()
        .filter(|n| w.has(&format!("arch-card-{}", n.key)))
        .count();
    assert_eq!(drawn, layout.nodes.len());
}

#[gpui::test]
fn a_long_outline_builds_only_the_rows_on_screen(cx: &mut TestAppContext) {
    let mut w = shop(cx, Some(found(with_components(3_000))));
    let rows = w.count(|v, cx| v.outline().read(cx).row_count());
    assert!(rows > 3_000);
    let built = w.count(|v, cx| v.outline().read(cx).rows_built());
    assert!(built < 100, "built {built} rows");
}

// ------------------------------------------------------------------ themes

#[gpui::test]
fn the_light_and_high_contrast_themes_render(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let api = w.part("api");
    let tone = w.layout().nodes[w.layout().node_by_key(&api).unwrap()].tone;
    for kind in [ThemeKind::Light, ThemeKind::HighContrast, ThemeKind::Dark] {
        // The store's theme (the window maps it onto the theme's global, as the desktop does).
        w.store.cycle_theme();
        assert_eq!(w.store.state().theme, kind);
        w.window
            .update(|_, cx| gitaverse_ui_theme::set_theme(cx, kind));
        w.settle();
        let t = Theme::for_kind(kind);
        assert!(w.has(&format!("arch-card-{api}")));
        assert!(
            w.has(&format!(
                "arch-card-{api}-chip-{}",
                color_tag(t.arch_color(tone))
            )),
            "{kind:?}: the chip in the theme's colour"
        );
    }
}

// ------------------------------------------------------------------ the Tab order

#[gpui::test]
fn tab_goes_from_the_canvas_to_the_legend_the_corner_the_outline_and_details(
    cx: &mut TestAppContext,
) {
    let mut w = demo_on(cx, Diagram::Containers);
    let view = w.view.clone();
    let focused = |w: &mut Win<'_>| {
        w.window.update(|window, cx| {
            let v = view.read(cx);
            let canvas = v.diagram().read(cx).focus_handle().is_focused(window);
            let outline = v.outline().read(cx).focus_handle().is_focused(window);
            let details = v.details().read(cx).focus_handle().is_focused(window);
            (canvas, outline, details)
        })
    };
    w.focus_canvas();
    assert_eq!(focused(&mut w), (true, false, false));
    let next = |w: &mut Win<'_>| {
        w.window.update(gpui::Window::focus_next);
        w.settle();
    };
    let mut legend_seen = false;
    let mut steps = 0;
    while !focused(&mut w).1 {
        next(&mut w);
        steps += 1;
        assert!(steps < 40, "Tab reaches the outline");
        assert!(!focused(&mut w).0, "the canvas comes first");
        legend_seen |= w.v().legend_hover.is_some();
    }
    assert!(legend_seen, "the legend's entries come before the outline");
    assert!(
        steps > 4,
        "the legend and the corner controls are on the way"
    );
    let mut more = 0;
    while !focused(&mut w).2 {
        next(&mut w);
        more += 1;
        assert!(more < 10, "Tab reaches Details after the outline");
    }
}

/// A panel's divider is the last stop of its panel, not the first one of the view.
#[gpui::test]
fn tab_reaches_each_divider_after_its_panel(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    if !w.v().outline_open {
        w.store.toggle_panel(Panel::Left);
        w.settle();
    }
    let view = w.view.clone();
    let next = |w: &mut Win<'_>| {
        w.window.update(gpui::Window::focus_next);
        w.settle();
    };
    // Home gives the panel its smallest width where its divider has the focus.
    let resized = |w: &mut Win<'_>, panel: Panel| {
        w.window.simulate_keystrokes("home");
        w.settle();
        w.store.state().panel_size(panel).is_some()
    };
    w.window.update(gpui::Window::blur);
    next(&mut w);
    let first = w.window.update(|window, cx| window.focused(cx));
    assert!(first.is_some());
    assert!(!resized(&mut w, Panel::Left) && !resized(&mut w, Panel::Right));

    for panel in [Panel::Left, Panel::Right] {
        w.window.update(|window, cx| {
            let v = view.read(cx);
            let focus = match panel {
                Panel::Left => v.outline().read(cx).focus_handle(),
                Panel::Right | Panel::Bottom => v.details().read(cx).focus_handle(),
            }
            .clone();
            window.focus(&focus, cx);
        });
        w.settle();
        let mut steps = 0;
        loop {
            next(&mut w);
            steps += 1;
            assert!(steps < 20, "Tab reaches the divider after {panel:?}");
            if resized(&mut w, panel) {
                break;
            }
        }
    }
}

// ------------------------------------------------------------------ a card's rows and band

/// Asserts that every row of every card lies inside its card and is as high as its measure
/// times the drawn zoom, that the kind line starts at the name's x and the further lines at the
/// chip's, and that an entity's and a component's card have no path row.
fn assert_rows(w: &mut Win<'_>, what: &str) {
    let z = w.drawn_zoom();
    assert_eq!(
        level_of_detail(z),
        Lod::Full,
        "{what}: the whole card at {z}"
    );
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a card's measures at a zoom"
    )]
    let (row, line) = ((CARD_NAME_ROW * z) as f32, (CARD_LINE * z) as f32);
    for n in &w.layout().nodes {
        let key = &n.key;
        let card = w.bounds(&format!("arch-card-{key}"));
        let name = w.bounds(&format!("arch-card-{key}-name"));
        assert!(inside(name, card), "{what}: {key}'s name row is inside");
        assert!(
            near(name.size.height, row),
            "{what}: {key}'s name row {name:?}"
        );
        let kind = w.bounds(&format!("arch-card-{key}-kind"));
        assert!(inside(kind, card), "{what}: {key}'s kind line is inside");
        assert!(
            near(kind.size.height, line),
            "{what}: {key}'s kind line {kind:?}"
        );
        assert!(kind.origin.y >= name.origin.y + name.size.height - px(0.6));
        let title = w.bounds(&format!("arch-card-{key}-title"));
        let kind_text = w.bounds(&format!("arch-card-{key}-kind-text"));
        assert!(
            near(kind_text.origin.x, f32::from(title.origin.x)),
            "{what}: {key}'s kind line starts under the name"
        );
        let lines = n.card_lines();
        let mut last = kind;
        for i in 0..lines.len() {
            let b = w.bounds(&format!("arch-card-{key}-line-{i}"));
            assert!(
                inside(b, card),
                "{what}: {key}'s line {i} {b:?} in {card:?}"
            );
            assert!(near(b.size.height, line), "{what}: {key}'s line {i} {b:?}");
            assert!(
                near(b.origin.x, f32::from(name.origin.x)),
                "flush with the chip"
            );
            assert!(b.origin.y >= last.origin.y + last.size.height - px(0.6));
            last = b;
        }
        assert!(!w.has(&format!("arch-card-{key}-line-{}", lines.len())));
        if n.shape == Shape::Entity || n.kind == Some(ElementKind::Component) {
            assert_eq!(lines.len(), n.extra.len(), "{what}: {key} has no path row");
        }
    }
}

#[gpui::test]
fn every_row_of_a_card_fits_its_card_at_the_fitted_zoom_and_at_100(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    // Without motion a new layout is drawn in the same frame.
    w.store.set_arch_motion(false);
    w.settle();
    let env = w.v().model.unwrap().environments[0].id.clone();
    for (d, with_env) in [
        (Diagram::Context, false),
        (Diagram::Containers, false),
        (Diagram::Containers, true),
        (Diagram::Components, false),
        (Diagram::Data, false),
        (Diagram::Pipelines, false),
    ] {
        // Each diagram comes on screen afresh, without a zoom the user chose.
        w.store.set_arch_diagram(Diagram::Overview);
        w.store.set_arch_environment(with_env.then(|| env.clone()));
        w.settle();
        w.store.set_arch_diagram(d);
        w.settle();
        let what = format!("{d:?}{}", if with_env { " in an environment" } else { "" });
        let fit = w.fit_of(AUTO_FIT_MIN);
        w.assert_drawn(fit, &what);
        assert_rows(&mut w, &format!("{what}, fitted"));
        w.store.set_arch_zoom(1.0);
        w.settle();
        assert_rows(&mut w, &format!("{what}, at 100 %"));
        w.store.fit_arch_zoom(1.0);
    }
    // The entity's and the component's cards were among them.
    w.store.set_arch_diagram(Diagram::Data);
    w.settle();
    assert!(w.layout().nodes.iter().all(|n| n.shape == Shape::Entity));
}

#[gpui::test]
fn the_band_is_the_left_edge_of_the_cards_own_outline(cx: &mut TestAppContext) {
    use gitaverse_ui_model::architecture::Status;

    let mut w = demo_on(cx, Diagram::Containers);
    for zoom in [None, Some(1.0)] {
        if let Some(z) = zoom {
            w.store.set_arch_zoom(z);
            w.settle();
        }
        #[expect(clippy::cast_possible_truncation, reason = "a zoom")]
        let z = w.drawn_zoom() as f32;
        let layout = w.layout();
        let part = layout
            .nodes
            .iter()
            .find(|n| n.shape == Shape::Part)
            .unwrap();
        let external = layout
            .nodes
            .iter()
            .find(|n| n.shape == Shape::External)
            .unwrap();
        for n in [part, external] {
            let key = &n.key;
            // The border keeps its width below 100 %: 1 px, or 1.5 px for a new or changed part.
            let nominal = match n.status {
                Some(Status::New | Status::Changed) => 1.5,
                _ => BORDER,
            };
            let painted = nominal * z.max(1.0);
            assert!(
                w.has(&format!("arch-card-{key}-border-painted-{painted:.2}")),
                "{key}: {painted}"
            );
            let card = w.bounds(&format!("arch-card-{key}"));
            let face = w.bounds(&format!("arch-card-{key}-face"));
            let band = w.bounds(&format!("arch-card-{key}-band"));
            // The face is the frame's whole size.
            assert!(near(face.origin.x, f32::from(card.origin.x)), "{key}");
            assert!(near(face.origin.y, f32::from(card.origin.y)), "{key}");
            assert!(near(face.size.width, f32::from(card.size.width)), "{key}");
            assert!(near(face.size.height, f32::from(card.size.height)), "{key}");
            // The band starts at the face's inner left and top, a band wide and as high as the
            // face's inside.
            assert!(
                near(band.origin.x, f32::from(face.origin.x) + painted),
                "{key}: {band:?} in {face:?}"
            );
            assert!(near(band.origin.y, f32::from(face.origin.y) + painted));
            assert!(near(band.size.width, BAND * z), "{key}: {band:?}");
            assert!(near(
                band.size.height,
                f32::from(face.size.height) - 2.0 * painted
            ));
            // One fill: no layer of it over the band.
            assert!(!w.has(&format!("arch-card-{key}-fill")), "{key}");
        }
    }
}

// ------------------------------------------------------------------ the fit

#[gpui::test]
fn a_diagram_opens_fitted_in_its_first_frame_with_cards(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let fit = w.fit_of(AUTO_FIT_MIN);
    assert!(
        fit.0 < 1.0,
        "the demo's Containers is wider than the canvas"
    );
    let first = w.first_drawn().expect("cards were drawn");
    assert!(
        (first.0 - fit.0).abs() < 1e-6
            && (first.1.0 - fit.1.0).abs() < 0.01
            && (first.1.1 - fit.1.1).abs() < 0.01,
        "the first frame with cards is the fitted one: {first:?}, want {fit:?}"
    );
    w.assert_drawn(fit, "Containers");
    assert!(
        (w.v().zoom - fit.0).abs() < 1e-9,
        "the state has the fitted zoom"
    );
    assert!(
        w.v().user_zoom.is_empty(),
        "a fit is not a zoom the user chose"
    );
    w.assert_cards_inside("Containers");
    // A change of diagram fits the new one.
    w.click("tab-arch-tab-data");
    let fit = w.fit_of(AUTO_FIT_MIN);
    w.assert_drawn(fit, "Data");
    let first = w.first_drawn().unwrap();
    assert!(
        (first.0 - fit.0).abs() < 1e-6,
        "Data's first frame is fitted"
    );
    w.assert_cards_inside("Data");
}

#[gpui::test]
fn every_diagram_of_the_demo_opens_inside_the_canvas_at_the_default_window(
    cx: &mut TestAppContext,
) {
    let mut w = demo(cx);
    w.resize(DEFAULT_VIEW.0, DEFAULT_VIEW.1);
    for d in Diagram::ALL.into_iter().filter(|d| is_canvas(*d)) {
        w.click(&format!("tab-arch-tab-{}", d.name()));
        let fit = w.fit_of(AUTO_FIT_MIN);
        w.assert_drawn(fit, &format!("{d:?}"));
        w.assert_cards_inside(&format!("{d:?}"));
        assert!(w.under_corner().is_empty(), "{d:?}: {:?}", w.under_corner());
    }
}

/// A system with seven external systems: its Context is a tall column that the plain fit puts
/// down to the canvas's bottom, under the corner controls.
fn seven_externals() -> ArchModel {
    let mut m = demo_model();
    let actors: Vec<ElementId> = m.actors.iter().map(|a| a.id.clone()).collect();
    m.actors.clear();
    m.relations
        .retain(|r| !actors.contains(&r.from) && !actors.contains(&r.to));
    let template = m.externals.first().cloned().expect("an external system");
    let mut i = 0;
    while m.externals.len() < 7 {
        let mut e = template.clone();
        let name = format!("extra-{i}");
        e.id = ElementId::external_product(&name);
        e.name = Arc::from(name.as_str());
        e.product = Some(Arc::from(name.as_str()));
        m.externals.push(e);
        i += 1;
    }
    m
}

#[gpui::test]
fn a_fitted_picture_stays_clear_of_the_corner_controls(cx: &mut TestAppContext) {
    let mut w = shop(cx, Some(found(seven_externals())));
    w.store.set_arch_motion(false);
    w.click("tab-arch-tab-context");
    let layout = w.layout();
    assert_eq!(
        layout
            .nodes
            .iter()
            .filter(|n| n
                .id
                .as_ref()
                .is_some_and(|id| id.kind() == ElementKind::External))
            .count(),
        7,
        "seven external systems"
    );
    // The plain fit would put a card under the controls: the fit gives way.
    let size = w.canvas_size();
    let plain = plain_fit(&layout, size, AUTO_FIT_MIN);
    assert!(
        w.gives_way(&layout, plain, place_of(&layout, plain, size)),
        "the plain fit covers a card"
    );
    let first = w.first_drawn().expect("cards were drawn");
    let fit = w.fit_of(AUTO_FIT_MIN);
    assert!(
        (first.0 - fit.0).abs() < 1e-6 && (first.1.1 - fit.1.1).abs() < 0.01,
        "the first frame with cards is clear of the controls: {first:?}, want {fit:?}"
    );
    w.assert_drawn(fit, "the first fit");
    assert!(w.under_corner().is_empty(), "{:?}", w.under_corner());
    w.assert_cards_inside("the first fit");
    // Fit and `0`, from 100 %.
    w.focus_canvas();
    w.keys("1");
    w.click("button-arch-fit");
    let exact = w.fit_of(gitaverse_ui_model::ARCH_ZOOM_MIN);
    w.assert_drawn(exact, "after Fit");
    assert!(
        w.under_corner().is_empty(),
        "after Fit: {:?}",
        w.under_corner()
    );
    w.focus_canvas();
    w.keys("1");
    w.keys("0");
    w.assert_drawn(exact, "after 0");
    assert!(
        w.under_corner().is_empty(),
        "after 0: {:?}",
        w.under_corner()
    );
}

#[gpui::test]
fn the_fit_gives_way_only_when_a_card_would_be_covered(cx: &mut TestAppContext) {
    // The zooms the demo's diagrams opened at in this window before the fit kept clear of the
    // corner controls: none of them covered a card, so none changed.
    let before = [
        (Diagram::Context, 1.08),
        (Diagram::Containers, 0.64),
        (Diagram::Components, 1.12),
        (Diagram::Data, 1.08),
        (Diagram::Pipelines, 0.64),
    ];
    let mut w = demo(cx);
    for (d, zoom) in before {
        w.click(&format!("tab-arch-tab-{}", d.name()));
        let layout = w.layout();
        let size = w.canvas_size();
        let at = place_of(&layout, zoom, size);
        assert!(!w.gives_way(&layout, zoom, at), "{d:?} covers nothing");
        w.assert_drawn((zoom, at), &format!("{d:?}"));
    }
    // At the default window, a diagram whose plain fit keeps clear keeps it; one that would
    // cover a card gives way, and none is under the controls.
    w.resize(DEFAULT_VIEW.0, DEFAULT_VIEW.1);
    for (d, _) in before {
        w.click(&format!("tab-arch-tab-{}", d.name()));
        let layout = w.layout();
        let size = w.canvas_size();
        let plain = plain_fit(&layout, size, AUTO_FIT_MIN);
        let at = place_of(&layout, plain, size);
        if !w.gives_way(&layout, plain, at) {
            w.assert_drawn((plain, at), &format!("{d:?} at the default window"));
        }
        assert!(w.under_corner().is_empty(), "{d:?}: {:?}", w.under_corner());
    }
}

#[gpui::test]
fn revealing_a_part_keeps_it_clear_of_the_controls(cx: &mut TestAppContext) {
    let mut w = shop(cx, Some(found(seven_externals())));
    w.store.set_arch_motion(false);
    w.click("tab-arch-tab-context");
    // At 100 % the last external system is below the canvas: End scrolls to it.
    w.focus_canvas();
    w.keys("1");
    let before = w.drawn_offset();
    w.keys("end");
    let last = w.v().cursor.expect("the keyboard's part");
    let key = w
        .layout()
        .nodes
        .iter()
        .find(|n| n.id.as_ref() == Some(&last))
        .map(|n| n.key.clone())
        .expect("its card");
    assert_ne!(
        w.drawn_offset(),
        before,
        "End moved the last part out from under the controls"
    );
    let card = w.bounds(&format!("arch-card-{key}"));
    let corner = w.bounds("arch-zoom");
    assert!(
        !card.intersects(&corner),
        "the last part {card:?} is under the controls {corner:?}"
    );
    assert!(
        inside(card, w.bounds("arch-canvas")),
        "the last part is on the canvas"
    );
}

#[gpui::test]
fn headings_keep_nine_pixels(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    w.store.set_arch_motion(false);
    let fitted = w.v().zoom;
    assert!(fitted > 0.5 && fitted < 0.86, "the fitted zoom {fitted}");
    assert_eq!(w.font_of("arch-lane-0"), "9.00", "at the fitted zoom");
    for (zoom, want) in [(0.5, "9.00"), (1.0, "10.50"), (0.4, "7.00")] {
        w.store.set_arch_zoom(zoom);
        w.settle();
        assert_eq!(w.font_of("arch-lane-0"), want, "a lane's heading at {zoom}");
    }
    w.click("tab-arch-tab-components");
    w.store.set_arch_zoom(0.5);
    w.settle();
    let layer = w.layout().groups[0].key.clone();
    assert_eq!(
        w.font_of(&format!("arch-layer-{layer}")),
        "9.00",
        "a layer's label at 50 %"
    );
}

#[gpui::test]
fn dots_keep_three_quarters(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    w.store.set_arch_zoom(0.5);
    w.settle();
    let view = w.view.clone();
    let painted = w
        .window
        .update(|_, cx| view.read(cx).dots().read(cx).painted());
    assert!(!painted.is_empty(), "dots run with nothing highlighted");
    // Nothing is highlighted: every link is at rest.
    let want = gitaverse_ui_model::architecture::FLOW_CALM_RADIUS * 0.75;
    for d in &painted {
        assert!(
            (d.radius - want).abs() < 1e-4,
            "a dot of radius {}, want {want}",
            d.radius
        );
    }
}

#[gpui::test]
fn a_picture_larger_than_the_canvas_opens_at_half_from_the_edge(cx: &mut TestAppContext) {
    let mut w = shop(cx, Some(found(with_containers(30))));
    w.click("tab-arch-tab-containers");
    let layout = w.layout();
    let (cw, ch) = w.canvas_size();
    #[expect(clippy::cast_possible_truncation, reason = "a picture's size")]
    let (pw, ph) = ((layout.width * 0.5) as f32, (layout.height * 0.5) as f32);
    assert!(ph > ch && pw < cw, "taller than the canvas even at 50 %");
    w.assert_drawn((0.5, ((cw - pw) / 2.0, FIT_EDGE)), "a tall picture");
}

#[gpui::test]
fn a_resize_fits_again_until_the_user_moves_the_view(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    w.store.set_arch_motion(false);
    w.settle();
    let layouts = w.store.arch_layouts_built();
    let paths = w.count(ArchitectureView::paths_built);
    w.resize(1200.0, 760.0);
    let fit = w.fit_of(AUTO_FIT_MIN);
    w.assert_drawn(fit, "after a resize");
    assert!(!w.user_moved());
    // A drag: the view is the user's, and a resize leaves it.
    let from = w.empty_spot();
    w.drag(from, (60.0, 40.0), None);
    assert!(w.user_moved());
    let kept = (w.drawn_zoom(), w.drawn_offset());
    w.resize(1440.0, 900.0);
    w.assert_drawn(kept, "a resize after a drag");
    // Fit gives the view back to the fit, exactly; a resize fits again.
    w.click("button-arch-fit");
    assert!(!w.user_moved());
    assert!(w.v().user_zoom.is_empty());
    w.resize(1100.0, 700.0);
    let exact = w.fit_of(gitaverse_ui_model::ARCH_ZOOM_MIN);
    w.assert_drawn(exact, "a resize after Fit");
    // A wheel zoom: the view is the user's.
    let centre = w.bounds("arch-canvas").center();
    w.window.simulate_event(ScrollWheelEvent {
        position: centre,
        delta: ScrollDelta::Pixels(point(px(0.0), px(10.0))),
        modifiers: Modifiers::control(),
        touch_phase: TouchPhase::Moved,
    });
    w.settle();
    assert!(w.user_moved());
    assert!(w.v().user_zoom.contains_key(&Diagram::Containers));
    let kept = (w.drawn_zoom(), w.drawn_offset());
    w.resize(1300.0, 820.0);
    w.assert_drawn(kept, "a resize after a wheel zoom");
    // `0` fits; `+` makes the view the user's again.
    w.focus_canvas();
    w.keys("0");
    assert!(!w.user_moved());
    w.keys("+");
    assert!(w.user_moved());
    let kept = (w.drawn_zoom(), w.drawn_offset());
    w.resize(1440.0, 900.0);
    w.assert_drawn(kept, "a resize after +");
    // None of it laid anything out or built a path.
    assert_eq!(w.store.arch_layouts_built(), layouts);
    assert_eq!(w.count(ArchitectureView::paths_built), paths);
}

#[gpui::test]
fn a_diagram_the_user_zoomed_comes_back_at_that_zoom(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    w.store.set_arch_motion(false);
    w.focus_canvas();
    w.keys("+");
    let chosen = w.v().zoom;
    assert_eq!(w.v().user_zoom.get(&Diagram::Containers), Some(&chosen));
    w.click("tab-arch-tab-data");
    let fit = w.fit_of(AUTO_FIT_MIN);
    w.assert_drawn(fit, "Data, fitted");
    assert!(!w.v().user_zoom.contains_key(&Diagram::Data));
    w.click("tab-arch-tab-containers");
    let place = w.place_clear(chosen);
    w.assert_drawn((chosen, place), "Containers at the zoom the user chose");
    assert!(w.user_moved());
    // `0` fits it, lets the zoom go, and a resize fits again.
    w.focus_canvas();
    w.keys("0");
    assert!(w.v().user_zoom.is_empty());
    w.resize(1200.0, 800.0);
    let exact = w.fit_of(gitaverse_ui_model::ARCH_ZOOM_MIN);
    w.assert_drawn(exact, "a resize after 0");
}

// ------------------------------------------------------------------ the pointer

#[gpui::test]
fn a_click_makes_the_part_the_keyboards_and_the_empty_canvas_clears(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    w.store.set_arch_motion(false);
    w.settle();
    let layout = w.layout();
    let layouts = w.store.arch_layouts_built();
    let paths = w.count(ArchitectureView::paths_built);
    let api = w.part("api");
    let api_id = w.id_of("api");
    w.click(&format!("arch-card-{api}"));
    assert_eq!(w.v().selection, Some(api_id.clone()));
    assert_eq!(w.v().cursor, Some(api_id.clone()));
    // A pointer click leaves no focus frame and no ring.
    assert!(!w.has("arch-canvas-focus-frame"));
    assert!(!w.has(&format!("arch-card-{api}-ring")));
    // The arrow keys go on from the clicked part.
    let i = layout.node_by_key(&api).unwrap();
    let (dir, key) = [
        (Move::Down, "down"),
        (Move::Up, "up"),
        (Move::Right, "right"),
    ]
    .into_iter()
    .find(|(m, _)| arch_move(&layout, i, *m).is_some())
    .expect("a part next to api");
    let want = layout.nodes[arch_move(&layout, i, dir).unwrap()].clone();
    w.keys(key);
    assert_eq!(w.v().cursor, want.id.clone(), "{key} from api");
    // After a key the focus marks are drawn.
    assert!(w.has("arch-canvas-focus-frame"));
    assert!(w.has(&format!("arch-card-{}-ring", want.key)));
    // A click on the empty canvas clears the selection and the keyboard's part.
    let spot = w.empty_spot();
    w.window.simulate_click(spot, Modifiers::none());
    w.settle();
    assert_eq!(w.v().selection, None);
    assert_eq!(w.v().cursor, None);
    assert!(!w.has("arch-canvas-focus-frame"));
    // A selection lays nothing out and builds no path.
    assert_eq!(w.store.arch_layouts_built(), layouts);
    assert_eq!(w.count(ArchitectureView::paths_built), paths);
}

#[gpui::test]
fn the_end_of_a_drag_neither_selects_nor_clears(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    w.store.set_arch_motion(false);
    w.settle();
    let api = w.part("api");
    let api_id = w.id_of("api");
    w.click(&format!("arch-card-{api}"));
    assert_eq!(w.v().selection, Some(api_id.clone()));
    // A drag that ends on the empty canvas.
    let from = w.empty_spot();
    w.drag(from, (50.0, 30.0), None);
    assert_eq!(w.v().selection, Some(api_id.clone()));
    assert_eq!(w.v().cursor, Some(api_id.clone()));
    // A drag that ends on a card.
    let web = w.part("web");
    let from = w.empty_spot();
    let m = Modifiers::none();
    w.window.simulate_mouse_down(from, MouseButton::Left, m);
    let at = point(from.x + px(30.0), from.y + px(30.0));
    w.window.simulate_mouse_move(at, Some(MouseButton::Left), m);
    w.settle();
    let card = w.bounds(&format!("arch-card-{web}")).center();
    w.window
        .simulate_mouse_move(card, Some(MouseButton::Left), m);
    w.settle();
    let card = w.bounds(&format!("arch-card-{web}")).center();
    w.window.simulate_mouse_up(card, MouseButton::Left, m);
    w.settle();
    assert_eq!(
        w.v().selection,
        Some(api_id.clone()),
        "the drag selected nothing"
    );
    assert_eq!(w.v().cursor, Some(api_id));
}

// ------------------------------------------------------------------ chips, Details

#[gpui::test]
fn an_actors_chip_is_round_wherever_it_is_drawn(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Context);
    let model = w.v().model.unwrap();
    let actor = model.actors.first().cloned().expect("the demo's actor");
    // The legend's entry of the kind Actor.
    assert!(w.has(&format!("arch-legend-{}-chip-round", Tone::Actor.name())));
    for tone in Tone::KINDS.into_iter().filter(|t| *t != Tone::Actor) {
        assert!(!w.has(&format!("arch-legend-{}-chip-round", tone.name())));
    }
    // The outline's row (filtered to it, so that it is on screen).
    w.store.set_arch_filter(&actor.name);
    w.settle();
    assert!(w.has(&format!("arch-outline-{}-chip-round", actor.id)));
    w.store.set_arch_filter("");
    w.settle();
    // A relation row of Details whose other end is the actor.
    let part = model
        .relations
        .iter()
        .find(|r| r.from.kind() == ElementKind::Actor)
        .map(|r| r.to.clone())
        .expect("the actor uses a part");
    let rel = gitaverse_ui_model::architecture::details(&model, None, &part)
        .unwrap()
        .relations
        .into_iter()
        .find(|r| r.other.kind() == ElementKind::Actor)
        .expect("a relation with the actor");
    w.store.select_arch_element(Some(part));
    w.settle();
    assert!(w.has(&format!("arch-relation-{}-chip-round", rel.id)));
    // In Components the same colour is a layer: square.
    w.click("tab-arch-tab-components");
    for g in &w.layout().groups {
        assert!(!w.has(&format!("arch-legend-{}-chip-round", g.tone.name())));
    }
    // The Overview's rows of the demo are not actors: square.
    w.click("tab-arch-tab-overview");
    let api = model.containers.iter().find(|c| &*c.name == "api").unwrap();
    assert!(w.has(&format!("arch-overview-row-{}-chip-square", api.id)));
}

#[gpui::test]
fn a_secret_named_config_row_has_one_key_on_its_chip(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let tail = |w: &mut Win<'_>, name: &str| {
        let key = ElementId::config_key(name).to_string();
        let row = w.bounds(&format!("arch-outline-{key}"));
        let detail = w.bounds(&format!("arch-outline-{key}-detail"));
        f32::from(row.origin.x + row.size.width - (detail.origin.x + detail.size.width))
    };
    w.store.set_arch_filter("SENDGRID");
    w.settle();
    let secret = tail(&mut w, "SENDGRID_API_KEY");
    w.store.set_arch_filter("S3_BUCKET");
    w.settle();
    let plain = tail(&mut w, "S3_BUCKET");
    assert!(
        near_f(secret, plain),
        "nothing follows a secret row's text but its right padding: {secret} against {plain}"
    );
    w.store.set_arch_filter("");
}

#[gpui::test]
fn a_long_evidence_place_stays_in_a_narrow_panel(cx: &mut TestAppContext) {
    let mut m = demo_model();
    let api = m.containers.iter_mut().find(|c| &*c.name == "api").unwrap();
    api.evidence[0].path = Arc::from("crates/example-adapter-hosting-service/Cargo.toml");
    let mut w = shop(cx, Some(found(m)));
    w.click("tab-arch-tab-containers");
    let api = w.part("api");
    w.click(&format!("arch-card-{api}"));
    let panel = w.bounds("arch-details");
    let row = w.bounds("arch-evidence-0");
    let place = w.bounds("arch-evidence-0-place");
    let dir = w.bounds("arch-evidence-0-dir");
    let file = w.bounds("arch-evidence-0-file");
    let word = w.bounds("arch-evidence-0-confidence");
    let matched = w.bounds("arch-evidence-0-matched");
    assert!(inside(row, panel), "the row stays in the panel");
    assert!(inside(place, row), "the place's box ends inside the row");
    assert!(
        inside(word, panel),
        "the confidence word is still in the panel"
    );
    assert!(word.origin.x >= place.origin.x + place.size.width - px(0.6));
    // The file name with its lines keeps its full width; the folders give way.
    let chars = 12.0_f32; // "Cargo.toml:1"
    let em = f32::from(gitaverse_ui_theme::metrics::font::LABEL);
    assert!(inside(file, place), "the file name is inside the place");
    assert!(
        f32::from(file.size.width) >= chars * em * 0.55,
        "the file name keeps its full width: {file:?}"
    );
    let folders = 39.0_f32; // "crates/example-adapter-hosting-service/"
    assert!(
        f32::from(dir.size.width) < folders * em * 0.55,
        "the folders are cut: {dir:?}"
    );
    assert!(dir.origin.x + dir.size.width <= file.origin.x + px(0.6));
    assert!(inside(matched, row));
    assert!(matched.origin.y >= place.origin.y + place.size.height - px(0.6));
    let indent = f32::from(gitaverse_ui_theme::metrics::icon::SMALL)
        + f32::from(gitaverse_ui_theme::metrics::space::PX6);
    assert!(
        near(matched.origin.x + px(indent), f32::from(place.origin.x)),
        "what matched is indented under the place"
    );
}

#[gpui::test]
fn the_outline_and_details_have_heads_level_with_the_pane_head(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    let pane = w.bounds("arch-head");
    let height = f32::from(gitaverse_ui_theme::metrics::frame::PANE_HEAD);
    for head in ["arch-outline-head", "arch-details-head"] {
        let b = w.bounds(head);
        assert!(near(b.size.height, height), "{head} {b:?}");
        assert!(
            near(b.origin.y, f32::from(pane.origin.y)),
            "{head} is level"
        );
    }
    assert!(
        w.bounds("arch-outline-filter").origin.y
            >= w.bounds("arch-outline-head").origin.y + px(height)
    );
    let api = w.part("api");
    w.click(&format!("arch-card-{api}"));
    let head = w.bounds("arch-details-head");
    let content = w.bounds("arch-details-content");
    assert!(
        content.origin.y >= head.origin.y + head.size.height - px(0.6),
        "the content scrolls under the head"
    );
}

// ------------------------------------------------------------------ Components as the mock

impl Win<'_> {
    /// The left and right edges of every layer's background drawn in Components.
    fn layer_edges(&mut self) -> Vec<(String, f32, f32)> {
        let keys: Vec<String> = self.layout().groups.iter().map(|g| g.key.clone()).collect();
        keys.into_iter()
            .map(|k| {
                let b = self.bounds(&format!("arch-layer-{k}"));
                let left = f32::from(b.origin.x);
                (k, left, left + f32::from(b.size.width))
            })
            .collect()
    }
}

#[gpui::test]
fn a_component_card_draws_its_name_without_the_shared_prefix(cx: &mut TestAppContext) {
    let mut m = demo_model();
    for c in &mut m.components {
        c.name = Arc::from(format!("acme-{}", c.name));
    }
    let mut w = shop(cx, Some(found(m)));
    w.click("tab-arch-tab-components");
    let layout = w.layout();
    assert_eq!(layout.nodes.len(), 7);
    for n in &layout.nodes {
        let short = n.title.strip_prefix("acme-").expect("a prefixed name");
        assert_eq!(n.card_title, short);
        assert!(
            w.has(&format!("arch-card-{}-shows:{short}", n.key)),
            "{} draws {short}",
            n.title
        );
        assert!(!w.has(&format!("arch-card-{}-shows:{}", n.key, n.title)));
    }
    // The full name stays the card's accessible name and its tooltip's first line.
    let api_client = &layout.nodes[layout
        .node_by_key("cmp:packages/api-client")
        .expect("api-client")];
    assert!(api_client.name.starts_with("acme-api-client, "));
    assert!(api_client.tooltip().starts_with("acme-api-client\n"));
}

#[gpui::test]
fn the_layers_of_components_share_their_left_and_right_edges(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Components);
    w.store.set_arch_motion(false);
    w.settle();
    let edges = w.layer_edges();
    assert!(edges.len() >= 3, "{edges:?}");
    let (_, left, right) = edges[0].clone();
    for (key, l, r) in &edges {
        assert!(
            (l - left).abs() <= 0.5 && (r - right).abs() <= 0.5,
            "{key} spans {l}..{r}, the first layer {left}..{right}"
        );
    }
    // The demo's components keep their names.
    for n in &w.layout().nodes {
        assert!(w.has(&format!("arch-card-{}-shows:{}", n.key, n.title)));
    }
}

// ------------------------------------------------------------------ change over time (wave 4)

/// Change over time in the view (F-199; ui-spec.md sections 5 to 8 and 15.3 to 15.7): status
/// badges and borders, removed parts kept in place, the glow and the age of fairly new parts,
/// the Since button and menu, a change of Since as a transition with its pulses, the legend's
/// Status and Fairly new groups, the outline's status chips, `]` and `[`, the Changes card and
/// Details' change lines. On the demo (its baseline 30 days back and its ages) and on the fake
/// bridge.
mod change_over_time {
    use super::*;

    use gitaverse_ui_model::architecture::{
        AgeStep, ArchBaseline, ArchBaselines, BaselineState, FrameRef, LABEL_FONT, PULSE_MS, Since,
        Status, StatusFilter, arch_frame, demo_ages, demo_baseline, demo_baselines, draws_label,
        highlight, label_point, label_scale, link_marks, pulse_glow, since_label,
    };

    impl Win<'_> {
        /// Lets every transition, pulse and fade end, and draws the still picture.
        fn calm(&mut self) {
            self.advance(u64::from(PULSE_MS) + 100);
            self.next_frame();
            assert!(self.v().transition.is_none(), "the transition ended");
        }

        fn node(&self, title: &str) -> ArchNode {
            self.layout()
                .nodes
                .iter()
                .find(|n| n.title == title)
                .cloned()
                .unwrap_or_else(|| panic!("no part {title}"))
        }

        fn since(&mut self, since: Since) {
            self.store.set_arch_since(since);
            self.settle();
        }
    }

    use gitaverse_ui_model::architecture::ArchNode;

    /// The demo on `diagram`, every first-appearance transition over.
    fn calm_demo(cx: &mut TestAppContext, diagram: Diagram) -> Win<'_> {
        let mut w = demo_on(cx, diagram);
        w.calm();
        w
    }

    fn tag(color: gpui::Rgba) -> String {
        color_tag(color)
    }

    fn theme_now(w: &mut Win<'_>) -> Theme {
        w.window.update(|_, cx| *gitaverse_ui_theme::theme(cx))
    }

    #[gpui::test]
    fn new_changed_and_removed_parts_wear_their_badge_and_border(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let t = theme_now(&mut w);
        assert!(matches!(w.v().baseline, BaselineState::Ready { .. }));
        let worker = w.part("worker");
        let redis = w.part("Redis");
        let mailgun = w.part("Mailgun");
        let api = w.part("api");
        for (key, word, upper, color) in [
            (&worker, "new", "NEW", t.add),
            (&redis, "changed", "CHANGED", t.warn),
        ] {
            assert!(w.has(&format!("arch-card-{key}-status-{word}")), "{key}");
            assert!(
                w.has(&format!("arch-card-{key}-badge-{upper}-1.00")),
                "{key}"
            );
            assert!(
                w.has(&format!("arch-card-{key}-border-{}-1.00", tag(color))),
                "{key}: the border in its status colour"
            );
        }
        // A removed part: greyed and hatched in its lane, its text at full strength.
        let m = format!("arch-card-{mailgun}");
        assert!(w.has(&format!("{m}-status-removed")));
        assert!(w.has(&format!("{m}-badge-REMOVED-1.00")));
        assert!(w.has(&format!("{m}-border-{}-0.75", tag(t.del))));
        assert!(w.has(&format!("{m}-hatch")));
        assert!(w.has(&format!("{m}-struck")));
        assert!(w.has(&format!("{m}-text-{}-1.00", tag(t.muted))));
        assert!(w.has(&format!("{m}-chip-{}", tag(t.faint))));
        assert!(
            (w.opacity(&mailgun) - 1.0).abs() < 1e-3,
            "never transparent"
        );
        let zoom = w.drawn_zoom();
        w.assert_cards_at(zoom);
        // A part without a status is as it was.
        assert!(w.has(&format!(
            "arch-card-{api}-border-{}-{:.2}",
            tag(t.line2),
            t.line2.a
        )));
        assert!(w.has(&format!("arch-card-{api}-text-{}-1.00", tag(t.text))));
        assert!(!w.has(&format!("arch-card-{api}-hatch")));
        // The legend's Status group with its counts.
        let layout = w.layout();
        for (status, word) in [
            (Status::New, "new"),
            (Status::Changed, "changed"),
            (Status::Removed, "removed"),
        ] {
            let mut n = layout
                .nodes
                .iter()
                .filter(|x| x.status == Some(status))
                .count();
            if status == Status::Removed {
                n += layout.hidden_removed;
            }
            assert!(n > 0, "{word}");
            assert!(
                w.has(&format!("arch-legend-status-{word}-{n}")),
                "{word} {n}"
            );
        }
        assert!(w.has("arch-legend-heading:Status since 30 days ago"));
        // "Show removed" off: the removed part leaves, the others close the gap.
        w.click("chip-arch-show-removed");
        assert!(!w.v().show_removed);
        w.calm();
        assert!(!w.has(&m));
        assert!(w.layout().node_by_key(&mailgun).is_none());
        assert!(w.has("arch-legend-status-removed-1"), "still counted");
        w.click("chip-arch-show-removed");
        w.calm();
        assert!(w.has(&m));
        // Without a baseline: no badge; the Status group stays, with no entries, and says why.
        w.since(Since::Nothing);
        w.calm();
        assert!(!w.has(&format!("arch-card-{worker}-badge-NEW-1.00")));
        assert!(w.has("arch-legend-group-Status"));
        assert!(w.has("arch-legend-Status-note"));
        assert!(!w.has("arch-legend-status-new"));
        assert!(!w.has("chip-arch-show-removed"));
        assert!(!w.has(&m), "nothing is removed without a baseline");
    }

    #[gpui::test]
    fn fairly_new_parts_glow_by_their_step_and_say_their_age(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let t = theme_now(&mut w);
        let mut steps = BTreeSet::new();
        for diagram in [Diagram::Containers, Diagram::Components] {
            w.store.set_arch_diagram(diagram);
            w.settle();
            w.calm();
            for n in &w.layout().nodes {
                let k = &n.key;
                if let Some(a) = &n.age {
                    let step = a.step.expect("a step");
                    steps.insert(step.word());
                    assert!(
                        w.has(&format!("arch-card-{k}-glow-{:.2}", step.glow())),
                        "{}: the glow of its step",
                        n.title
                    );
                    assert!(w.has(&format!("arch-card-{k}-step-{}", step.word())));
                    assert!(w.has(&format!("arch-card-{k}-age:{}", a.chip)));
                    assert!(w.has(&format!("arch-card-{k}-age-dot-{:.2}", step.dot())));
                    assert!(w.has(&format!("arch-card-{k}-age-text-{}", tag(t.muted))));
                } else {
                    assert!(!w.has(&format!("arch-card-{k}-age-line")), "{}", n.title);
                    assert!(!w.has(&format!("arch-card-{k}-age-kind")), "{}", n.title);
                }
            }
        }
        assert_eq!(steps.len(), AgeStep::ALL.len(), "a part of each step");
        w.store.set_arch_diagram(Diagram::Containers);
        w.settle();
        w.calm();
        let mq = w.node("RabbitMQ");
        assert!(w.has(&format!("arch-card-{}-age:not committed", mq.key)));
        let mailgun = w.node("Mailgun");
        assert!(mailgun.age.is_none(), "a removed part has no age");
        assert!(!w.has(&format!("arch-card-{}-age-line", mailgun.key)));
        // The legend's Fairly new group: four glow swatches.
        for step in AgeStep::ALL {
            assert!(w.has(&format!("arch-legend-age-{}", step.word())));
            assert!(w.has(&format!("arch-legend-glow-{:.2}", step.glow())));
        }
        // High contrast: no glow and nothing in its place; the dot at full strength, the text
        // in `text`.
        let s3 = w.node("Amazon S3");
        assert_eq!(s3.status, None, "an unchanged young part");
        let step = s3.age.as_ref().and_then(|a| a.step).expect("an age");
        w.window
            .update(|_, cx| gitaverse_ui_theme::set_theme(cx, ThemeKind::HighContrast));
        w.settle();
        let hc = Theme::for_kind(ThemeKind::HighContrast);
        let k = &s3.key;
        assert!(!w.has(&format!("arch-card-{k}-glow-{:.2}", step.glow())));
        assert!(w.has(&format!(
            "arch-card-{k}-border-{}-{:.2}",
            tag(hc.line2),
            hc.line2.a
        )));
        assert!(w.has(&format!("arch-card-{k}-age-dot-1.00")));
        assert!(w.has(&format!("arch-card-{k}-age-text-{}", tag(hc.text))));
        assert!(w.has("arch-legend-age-dot"));
        assert!(!w.has(&format!("arch-legend-glow-{:.2}", AgeStep::Fresh.glow())));
    }

    #[gpui::test]
    fn the_since_button_shows_its_choice_and_its_menu_chooses(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let label = since_label(&w.v());
        assert_eq!(label, "Since: 30 days ago · 4 changes");
        assert!(w.has(&format!("arch-since-label:{label}")));
        w.click("button-arch-since");
        assert_eq!(
            w.v().menu,
            Some(gitaverse_ui_model::architecture::ArchMenu::Since)
        );
        for entry in [
            "last-commit",
            "commits-10",
            "commits-50",
            "days-7",
            "days-30",
            "days-90",
            "tag-v1.2.0",
            "tag-v1.1.0",
            "nothing",
        ] {
            assert!(w.has(&format!("menu-item-arch-since-{entry}")), "{entry}");
        }
        assert!(w.has("arch-since-rev"));
        // 90 days back is not in the demo's history: choosing it does nothing.
        w.click("menu-item-arch-since-days-90");
        assert_eq!(w.v().since, Since::DaysAgo(30));
        w.click("menu-item-arch-since-days-7");
        assert_eq!(w.v().since, Since::DaysAgo(7));
        assert_eq!(w.v().menu, None);
        assert!(w.has(&format!("arch-since-label:{}", since_label(&w.v()))));
        // A typed revision, applied with Enter.
        w.click("button-arch-since");
        w.click("arch-since-rev");
        w.window.simulate_input("v1.1.0");
        w.keys("enter");
        assert_eq!(w.v().since, Since::Rev("v1.1.0".to_owned()));
        // Nothing hides the changes, and the live region says so.
        w.click("button-arch-since");
        w.click("menu-item-arch-since-nothing");
        assert_eq!(w.v().since, Since::Nothing);
        assert!(w.has("arch-since-label:Since: nothing"));
        assert!(w.has("arch-live:Changes hidden."));
    }

    /// The demo's history on the fake bridge (as the store's tests script it): every commit's
    /// model is the demo's baseline, HEAD's is the shown model.
    fn history(b: &mut gitaverse_ui_model::test_support::FakeState, baselines: &ArchBaselines) {
        let a = &mut b.architecture;
        a.baselines.insert(SHOP.to_owned(), Ok(baselines.clone()));
        let base = |model: ArchModel, oid: &str, time_ms: i64| ArchBaseline {
            model: Arc::new(model),
            oid: oid.to_owned(),
            time_ms,
        };
        let head = baselines.head.clone().unwrap();
        a.at.insert(
            (SHOP.to_owned(), "HEAD".to_owned()),
            Ok(base(demo_model(), &head.oid, head.time_ms)),
        );
        let commits = baselines
            .commits_ago
            .values()
            .chain(baselines.days_ago.values())
            .chain(baselines.tags.iter().map(|t| &t.commit));
        for c in commits {
            a.at.insert(
                (SHOP.to_owned(), c.oid.clone()),
                Ok(base(demo_baseline(), &c.oid, c.time_ms)),
            );
        }
        a.ages.insert(SHOP.to_owned(), Ok(demo_ages(DEMO_NOW)));
    }

    #[gpui::test]
    fn the_since_button_says_when_the_baseline_is_read_and_when_it_cannot_be(
        cx: &mut TestAppContext,
    ) {
        let bridge = FakeBridge::new();
        history(&mut bridge.lock(), &demo_baselines(DEMO_NOW));
        let mut w = shop_with(cx, bridge);
        w.store.set_arch_diagram(Diagram::Containers);
        w.settle();
        assert!(matches!(w.v().baseline, BaselineState::Ready { .. }));
        w.bridge().lock().architecture.hold_at = true;
        w.since(Since::DaysAgo(7));
        assert_eq!(w.v().baseline, BaselineState::Loading);
        assert!(w.has("arch-since-label:Since: 7 days ago…"));
        assert!(w.has("arch-since-progress"));
        assert!(w.has("arch-canvas"), "the diagrams stay usable");
        let held = w.bridge().lock().architecture.at_held.len();
        w.bridge().release_architecture_at(held - 1);
        w.settle();
        assert!(matches!(w.v().baseline, BaselineState::Ready { .. }));
        assert!(!w.has("arch-since-progress"));
        assert!(w.has("arch-since-label:Since: 7 days ago · 4 changes"));
        w.bridge().lock().architecture.hold_at = false;
        // Ninety days back the history does not reach.
        w.since(Since::DaysAgo(90));
        assert!(matches!(w.v().baseline, BaselineState::Unavailable(_)));
        assert!(w.has("arch-since-label:Since: 90 days ago (not available)"));
    }

    #[gpui::test]
    fn a_change_of_since_moves_the_cards_and_pulses_what_became_new(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        w.since(Since::Nothing);
        w.calm();
        let worker = w.part("worker");
        let rest = AgeStep::Week.glow();
        assert!(w.has(&format!("arch-card-{worker}-glow-{rest:.2}")));
        w.since(Since::DaysAgo(30));
        let tr = w.v().transition.expect("a transition");
        assert!(
            tr.pulses.contains(&worker),
            "a part that has just become new"
        );
        let zoom = w.drawn_zoom();
        let canvas = w.bounds("arch-canvas");
        let (ox, oy) = w.drawn_offset();
        let at = |w: &mut Win<'_>, key: &str| {
            let b = w.bounds(&format!("arch-card-{key}"));
            (
                f32::from(b.origin.x - canvas.origin.x) - ox,
                f32::from(b.origin.y - canvas.origin.y) - oy,
            )
        };
        let check_frame = |w: &mut Win<'_>| {
            let now = w.store.now_ms();
            let frame = arch_frame(&tr, now);
            for nf in &frame.nodes {
                let key = match nf.node {
                    FrameRef::To(j) => tr.to.nodes[j].key.clone(),
                    FrameRef::From(i) => tr.from.nodes[i].key.clone(),
                };
                let got = at(w, &key);
                #[expect(clippy::cast_possible_truncation, reason = "canvas coordinates")]
                let want = ((nf.rect.x * zoom) as f32, (nf.rect.y * zoom) as f32);
                assert!(
                    (got.0 - want.0).abs() < 0.6 && (got.1 - want.1).abs() < 0.6,
                    "{key} at {got:?}, the frame's {want:?}"
                );
            }
        };
        w.next_frame();
        check_frame(&mut w);
        // Rising: above its step's strength, painted with the strength of this moment.
        w.advance(200);
        w.next_frame();
        check_frame(&mut w);
        let glow = pulse_glow(&tr, &worker, rest, w.store.now_ms());
        assert!(glow > rest, "{glow}");
        assert!(w.has(&format!("arch-card-{worker}-glow-{glow:.2}")));
        // The badge fades in over 200 ms: it is whole now.
        assert!(w.has(&format!("arch-card-{worker}-badge-NEW-1.00")));
        // The move is over at 440 ms: the cards are at the new places.
        w.advance(240);
        w.next_frame();
        assert!(w.v().transition.is_some(), "the pulse outlives the move");
        w.assert_cards_at(zoom);
        w.advance(u64::from(PULSE_MS) - 440);
        assert!(w.v().transition.is_none());
        w.next_frame();
        assert!(w.has(&format!("arch-card-{worker}-glow-{rest:.2}")));
    }

    #[gpui::test]
    fn the_badges_cross_fade_over_200_ms(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        w.since(Since::Nothing);
        w.calm();
        let redis = w.part("Redis");
        w.since(Since::DaysAgo(30));
        assert!(w.v().transition.is_some());
        w.advance(100);
        w.next_frame();
        assert!(w.has(&format!("arch-card-{redis}-badge-CHANGED-0.50")));
        w.advance(100);
        w.next_frame();
        assert!(w.has(&format!("arch-card-{redis}-badge-CHANGED-1.00")));
    }

    #[gpui::test]
    fn a_removed_part_leaves_and_the_part_below_it_moves_up(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let mailgun = w.part("Mailgun");
        // Against the last commit nothing is removed: Mailgun leaves its lane.
        w.since(Since::LastCommit);
        let tr = w.v().transition.expect("a transition");
        assert!(tr.from.node_by_key(&mailgun).is_some());
        assert!(tr.to.node_by_key(&mailgun).is_none());
        let moved: Vec<String> = tr
            .to
            .nodes
            .iter()
            .filter(|n| {
                tr.from
                    .node_by_key(&n.key)
                    .is_some_and(|i| tr.from.nodes[i].rect.y > n.rect.y + 1.0)
            })
            .map(|n| n.key.clone())
            .collect();
        assert!(!moved.is_empty(), "a part below it moves up");
        let key = moved[0].clone();
        let (y0, y1) = {
            let i = tr.from.node_by_key(&key).unwrap();
            let j = tr.to.node_by_key(&key).unwrap();
            (tr.from.nodes[i].rect.y, tr.to.nodes[j].rect.y)
        };
        let zoom = w.drawn_zoom();
        let canvas = w.bounds("arch-canvas");
        let (_, oy) = w.drawn_offset();
        w.advance(220);
        w.next_frame();
        let y = f64::from(
            f32::from(w.bounds(&format!("arch-card-{key}")).origin.y - canvas.origin.y) - oy,
        ) / zoom;
        assert!(
            y < y0 - 0.5 && y > y1 + 0.5,
            "{key} on its way up: {y} from {y0} to {y1}"
        );
        assert!(
            w.has(&format!("arch-card-{mailgun}")),
            "the leaving part is still drawn while it fades"
        );
        w.calm();
        assert!(!w.has(&format!("arch-card-{mailgun}")));
        w.assert_cards_at(zoom);
    }

    #[gpui::test]
    fn without_motion_a_change_of_since_draws_its_end_at_once(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let worker = w.part("worker");
        let mailgun = w.part("Mailgun");
        let rest = AgeStep::Week.glow();
        // The Motion chip off.
        w.click("chip-arch-motion");
        assert!(!w.v().motion);
        w.since(Since::Nothing);
        assert!(w.v().transition.is_none());
        assert!(!w.has(&format!("arch-card-{mailgun}")));
        let zoom = w.drawn_zoom();
        w.assert_cards_at(zoom);
        w.since(Since::DaysAgo(30));
        assert!(w.v().transition.is_none(), "nothing pulses");
        assert!(w.has(&format!("arch-card-{worker}-glow-{rest:.2}")));
        assert!(w.has(&format!("arch-card-{worker}-badge-NEW-1.00")));
        assert!(w.dots().0.is_empty(), "no dot");
        // Reduced motion, asked by the system.
        w.click("chip-arch-motion");
        assert!(w.v().motion);
        w.window.update(|_, cx| cx.set_reduce_motion(true));
        w.store.set_reduce_motion(true);
        w.settle();
        w.since(Since::Nothing);
        assert!(w.v().transition.is_none());
        w.since(Since::DaysAgo(30));
        assert!(w.v().transition.is_none());
        w.next_frame();
        assert!(w.has(&format!("arch-card-{worker}-glow-{rest:.2}")));
        assert!(w.has(&format!("arch-card-{mailgun}-status-removed")));
        let zoom = w.drawn_zoom();
        w.assert_cards_at(zoom);
        assert!(w.dots().0.is_empty(), "no dot");
    }

    #[gpui::test]
    fn the_status_entries_and_chips_light_and_filter_their_parts(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let layout = w.layout();
        w.hover("arch-legend-status-new");
        assert_eq!(w.v().legend_hover, Some(LegendKey::Status(Status::New)));
        w.calm();
        for n in &layout.nodes {
            let word = if n.status == Some(Status::New) {
                "lit"
            } else {
                "stepped"
            };
            assert!(w.has(&format!("arch-card-{}-{word}", n.key)), "{}", n.title);
        }
        w.click("arch-legend-status-new");
        assert_eq!(w.v().status_filter, StatusFilter::New);
        assert!(w.has("arch-legend-status-new-pressed"));
        assert!(w.has("arch-outline-status-new-pressed"));
        w.click("arch-legend-status-new");
        assert_eq!(w.v().status_filter, StatusFilter::All);
        w.leave();
        // The outline's chips.
        assert!(w.has("arch-outline-status-all-pressed"));
        w.click("arch-outline-status-changed");
        assert_eq!(w.v().status_filter, StatusFilter::Changed);
        w.click("arch-outline-status-changed");
        assert_eq!(w.v().status_filter, StatusFilter::All);
        w.click("arch-outline-status-removed");
        assert_eq!(w.v().status_filter, StatusFilter::Removed);
        // Escape clears the selection first, then the filter.
        w.focus_canvas();
        w.keys("escape");
        assert_eq!(w.v().status_filter, StatusFilter::All);
        // Rows: badge and age, a removed part's row muted and struck through.
        let worker = w.id_of("worker");
        let mailgun = w.id_of("Mailgun");
        assert!(w.has(&format!("arch-outline-{worker}-badge-NEW")));
        let age = w.node("worker").age.unwrap();
        assert!(w.has(&format!("arch-outline-{worker}-age:{}", age.chip)));
        assert!(w.has(&format!("arch-outline-{mailgun}-name-struck")));
        // Without a baseline the chips are gone.
        w.since(Since::Nothing);
        assert!(!w.has("arch-outline-status"));
    }

    #[gpui::test]
    fn the_brackets_move_the_keyboard_through_the_changed_parts(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let layout = w.layout();
        let order: Vec<&ArchNode> = layout
            .lanes
            .iter()
            .flat_map(|l| l.nodes.iter())
            .map(|i| &layout.nodes[*i])
            .filter(|n| n.status.is_some())
            .collect();
        assert!(order.len() >= 3);
        w.focus_canvas();
        w.keys("]");
        assert_eq!(w.v().cursor, order[0].id);
        w.keys("]");
        assert_eq!(w.v().cursor, order[1].id);
        w.keys("[");
        assert_eq!(w.v().cursor, order[0].id);
        w.keys("[");
        assert_eq!(w.v().cursor, order.last().unwrap().id, "it wraps");
    }

    #[gpui::test]
    fn the_changes_card_and_details_list_what_changed(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let redis = w.id_of("Redis");
        let worker = w.id_of("worker");
        let mailgun = w.id_of("Mailgun");
        let mq = w.id_of("RabbitMQ");
        // Details without a selection: the changes list, each row selecting its part.
        for (id, word) in [
            (&worker, "NEW"),
            (&mq, "NEW"),
            (&redis, "CHANGED"),
            (&mailgun, "REMOVED"),
        ] {
            assert!(w.has(&format!("arch-details-change-{id}-{word}")), "{id}");
        }
        assert!(w.has("arch-details-hint"));
        w.click(&format!("arch-details-change-{redis}"));
        assert_eq!(w.v().selection, Some(redis.clone()));
        // Details of a changed part: its change lines.
        assert!(w.has("arch-details-badge-CHANGED"));
        assert!(w.has("arch-details-change:Image: redis:7.2 → redis:7.4"));
        // Of a new, fairly new part: the age line and its change line.
        w.store.select_arch_element(Some(worker.clone()));
        w.settle();
        let d = gitaverse_ui_model::architecture::arch_details(&w.v(), &worker, w.store.now_ms())
            .unwrap();
        let line = d.age.clone().expect("an age line");
        assert!(line.starts_with("Fairly new: added 3 days ago"), "{line}");
        assert!(w.has(&format!("arch-details-age:{line}")));
        let changes = d.changes.expect("a Changes section");
        assert!(changes.lines[0].starts_with("New: not present in "));
        assert!(w.has(&format!("arch-details-change:{}", changes.lines[0])));
        // Of a removed part: its evidence is read from the baseline commit.
        w.store.select_arch_element(Some(mailgun.clone()));
        w.settle();
        assert!(w.has("arch-details-badge-REMOVED"));
        assert!(w.has("arch-evidence-0-note:Read from the baseline commit."));
        // The Overview's first card.
        w.store.select_arch_element(None);
        w.click("tab-arch-tab-overview");
        assert!(w.has("arch-overview-changes"));
        assert!(w.has("arch-overview-changes-counts:2 new · 1 changed · 1 removed"));
        for id in [&worker, &mq, &redis, &mailgun] {
            assert!(w.has(&format!("arch-overview-change-{id}")), "{id}");
        }
        let changes = w.bounds("arch-overview-changes");
        assert!(
            w.bounds("arch-overview-coverage").origin.y > changes.origin.y,
            "the Changes card comes first"
        );
        w.click(&format!("arch-overview-change-{mailgun}"));
        assert_eq!(w.v().selection, Some(mailgun));
        let s3 = w.id_of_model("Amazon S3");
        assert!(
            w.has(&format!("arch-overview-row-{s3}-age:2–3 w")),
            "the Overview's rows carry their age"
        );
    }

    impl Win<'_> {
        /// The id of the shown model's external system named `name`.
        fn id_of_model(&self, name: &str) -> ElementId {
            self.v()
                .model
                .unwrap()
                .externals
                .iter()
                .find(|e| &*e.name == name)
                .map_or_else(|| panic!("no external {name}"), |e| e.id.clone())
        }
    }

    #[gpui::test]
    fn links_wear_their_status_and_their_marks_keep_clear(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let layout = w.layout();
        let mut marks = Vec::new();
        for e in &layout.edges {
            let Some(s) = e.status.filter(|s| *s != Status::Unchanged) else {
                continue;
            };
            let word = gitaverse_ui_model::architecture::status_word(s).to_lowercase();
            let sel = format!("arch-link-mark-{}-{word}", e.key);
            assert!(w.has(&sel), "{sel}");
            marks.push(w.bounds(&sel));
        }
        assert!(marks.len() >= 2, "the demo has new and removed links");
        // Each mark stands where the view model put it, on its own link.
        let v = w.v();
        let hl = highlight(&v, &layout);
        let placed = link_marks(&v, &layout, &hl);
        assert_eq!(placed.len(), marks.len());
        for m in &placed {
            let e = &layout.edges[m.edge];
            let word = gitaverse_ui_model::architecture::status_word(m.status).to_lowercase();
            let b = w.bounds(&format!("arch-link-mark-{}-{word}", e.key));
            let want = w.on_screen(m.at);
            assert!(
                near(b.center().x, want.0) && near(b.center().y, want.1),
                "the mark of {} at {:?}, want {want:?}",
                e.key,
                b.center()
            );
        }
        for (i, a) in marks.iter().enumerate() {
            for b in marks.iter().skip(i + 1) {
                assert!(!a.intersects(b), "marks {a:?} and {b:?} overlap");
            }
        }
        // A shown label carries the status itself, in the mark's place.
        let worker = w.part("worker");
        w.hover(&format!("arch-card-{worker}"));
        let i = layout.node_by_key(&worker).unwrap();
        let lit = layout
            .edges
            .iter()
            .find(|e| (e.from == i || e.to == i) && e.status == Some(Status::New))
            .expect("a new link of the worker");
        assert!(w.has(&format!("arch-label-{}", lit.key)));
        assert!(!w.has(&format!("arch-link-mark-{}-new", lit.key)));
        // A new link's dots are painted in `add`.
        let t = theme_now(&mut w);
        let view = w.view.clone();
        let colors: Vec<String> = w.window.update(|_, cx| {
            view.read(cx)
                .dots()
                .read(cx)
                .painted()
                .iter()
                .map(|d| d.color.clone())
                .collect()
        });
        assert!(colors.contains(&tag(t.add)), "{colors:?}");
    }

    impl Win<'_> {
        /// Where the point `p` of the picture is drawn in the window.
        fn on_screen(&mut self, p: gitaverse_ui_model::graph::Point) -> (f32, f32) {
            let canvas = self.bounds("arch-canvas");
            let (ox, oy) = self.drawn_offset();
            let z = self.drawn_zoom();
            #[expect(clippy::cast_possible_truncation, reason = "canvas coordinates")]
            let at = (
                f32::from(canvas.origin.x) + ox + (p.x * z) as f32,
                f32::from(canvas.origin.y) + oy + (p.y * z) as f32,
            );
            at
        }

        /// The bounds of every label's pill drawn now, by link key, as wide as the view model
        /// estimates it with the app's fonts (`label_w` at the drawn zoom and its label scale)
        /// about the drawn centre. GPUI's test platform advances every character 0.6 em, wider
        /// than the app's fonts, so the width a pill is drawn here says nothing of the app's;
        /// the capture harness measures that with the real fonts (its check "no two labels of
        /// the api cover each other").
        fn label_bounds(&mut self) -> Vec<(String, Bounds<Pixels>)> {
            let layout = self.layout();
            let zoom = self.drawn_zoom();
            let s = zoom * label_scale(zoom);
            layout
                .edges
                .iter()
                .filter_map(|e| {
                    let sel = format!("arch-label-{}", e.key);
                    if !self.has(&sel) {
                        return None;
                    }
                    let b = self.bounds(&sel);
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "a label's width in pixels fits an f32"
                    )]
                    let w = px((e.label_w * s) as f32).min(b.size.width);
                    let x = b.center().x - w / 2.0;
                    Some((
                        e.key.clone(),
                        Bounds::new(point(x, b.origin.y), size(w, b.size.height)),
                    ))
                })
                .collect()
        }
    }

    #[gpui::test]
    fn a_label_is_centred_on_its_point_and_reads_at_9_px_or_more(cx: &mut TestAppContext) {
        assert!(
            (LABEL_FONT - f64::from(f32::from(gitaverse_ui_theme::metrics::font::CAPTION))).abs()
                < 1e-6,
            "the view model's label font is the theme's caption"
        );
        let mut w = calm_demo(cx, Diagram::Containers);
        let layout = w.layout();
        let api = w.id_of("api");
        w.store.set_arch_hover(Some(api));
        w.settle();
        assert!(w.drawn_zoom() < 0.85, "the demo opens fitted below 86 %");
        for (zoom, font) in [(None, "9.00"), (Some(1.0), "10.50")] {
            if let Some(z) = zoom {
                w.store.set_arch_zoom(z);
                w.settle();
            }
            let v = w.v();
            let hl = highlight(&v, &layout);
            let mut shown = 0;
            for (k, e) in layout.edges.iter().enumerate() {
                if !draws_label(&v, &layout, &hl, k) {
                    assert!(!w.has(&format!("arch-label-{}", e.key)), "{}", e.key);
                    continue;
                }
                shown += 1;
                let b = w.bounds(&format!("arch-label-{}", e.key));
                let want = w.on_screen(label_point(&v, &layout, &hl, k));
                assert!(
                    near(b.center().x, want.0) && near(b.center().y, want.1),
                    "{font}: the label of {} at {:?}, want {want:?}",
                    e.key,
                    b.center()
                );
                assert!(
                    w.has(&format!("arch-label-{}-font-{font}", e.key)),
                    "{font}: the font of {}",
                    e.key
                );
            }
            assert_eq!(shown, 9, "the api's nine labels");
            let labels = w.label_bounds();
            for (i, (ka, a)) in labels.iter().enumerate() {
                for (kb, b) in labels.iter().skip(i + 1) {
                    assert!(
                        !a.intersects(b),
                        "{font}: {ka} {a:?} and {kb} {b:?} overlap"
                    );
                }
            }
        }
    }

    #[gpui::test]
    fn the_labels_and_the_corner_controls_are_opaque_in_the_dark_theme(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let t = theme_now(&mut w);
        assert!(t.panel.a < 1.0, "the dark panel is glass");
        let api = w.id_of("api");
        w.store.set_arch_hover(Some(api));
        w.settle();
        let labels = w.label_bounds();
        assert_eq!(labels.len(), 9);
        for (key, _) in &labels {
            assert!(w.has(&format!("arch-label-{key}-solid")), "{key}");
        }
        assert!(w.has("arch-zoom-solid"));
    }

    #[gpui::test]
    fn no_dot_is_painted_on_a_label(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let api = w.id_of("api");
        w.store.set_arch_hover(Some(api));
        w.settle();
        let labels = w.label_bounds();
        assert_eq!(labels.len(), 9);
        let mut painted = 0;
        for _ in 0..12 {
            w.advance_both(150);
            let (dots, _) = w.dots();
            painted += dots.len();
            for (x, y) in dots {
                for (key, b) in &labels {
                    let inside = x > f32::from(b.origin.x) + 0.5
                        && x < f32::from(b.origin.x + b.size.width) - 0.5
                        && y > f32::from(b.origin.y) + 0.5
                        && y < f32::from(b.origin.y + b.size.height) - 0.5;
                    assert!(!inside, "a dot at ({x}, {y}) on the label of {key} {b:?}");
                }
            }
        }
        assert!(painted > 0, "the api's links carry dots");
    }

    #[gpui::test]
    fn hovering_with_a_baseline_lays_nothing_out(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        assert!(w.v().diff.is_some());
        let layouts = w.store.arch_layouts_built();
        let paths = w.count(ArchitectureView::paths_built);
        let lists = w.count(|v, cx| v.outline().read(cx).lists_built());
        let keys: Vec<String> = w.layout().nodes.iter().map(|n| n.key.clone()).collect();
        for i in 0..20 {
            let key = &keys[i % keys.len()];
            w.hover(&format!("arch-card-{key}"));
            w.leave();
        }
        w.hover("arch-legend-status-changed");
        w.leave();
        assert_eq!(w.store.arch_layouts_built(), layouts, "no layout");
        assert_eq!(w.count(ArchitectureView::paths_built), paths, "no paths");
        assert_eq!(
            w.count(|v, cx| v.outline().read(cx).lists_built()),
            lists,
            "no outline rows listed again"
        );
    }

    #[gpui::test]
    fn the_pane_head_wraps_and_never_cuts_since(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        for width in [1440.0, 1000.0, 820.0] {
            w.resize(width, 900.0);
            let head = w.bounds("arch-head");
            let controls = w.bounds("arch-head-controls");
            let since = w.bounds("button-arch-since");
            let tabs = w.bounds("arch-tabs");
            assert!(
                inside(controls, head),
                "{width}: the controls {controls:?} in {head:?}"
            );
            assert!(inside(since, head), "{width}: Since whole");
            assert!(inside(tabs, head), "{width}: the tabs whole");
            assert!(
                !tabs.intersects(&controls),
                "{width}: the controls do not cover the tabs"
            );
            if controls.origin.y > tabs.origin.y + tabs.size.height {
                assert!(head.size.height > gitaverse_ui_theme::metrics::frame::PANE_HEAD);
            }
        }
    }

    #[gpui::test]
    fn outline_rows_span_the_panel_and_keep_their_badge_whole(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let tree = w.bounds("arch-outline-tree");
        let worker = w.id_of("worker");
        let row = w.bounds(&format!("arch-outline-{worker}"));
        assert!(
            row.size.width > tree.size.width - px(24.0),
            "the row {row:?} spans the tree {tree:?}"
        );
        let badge = w.bounds(&format!("arch-outline-{worker}-badge-NEW"));
        assert!(inside(badge, row), "the badge stays whole");
        let age = w.node("worker").age.unwrap();
        let age = w.bounds(&format!("arch-outline-{worker}-age:{}", age.chip));
        assert!(inside(age, row), "the age stays whole");
    }

    #[gpui::test]
    fn the_live_region_speaks_the_change_of_since(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        w.since(Since::Nothing);
        assert!(w.has("arch-live:Changes hidden."));
        w.since(Since::DaysAgo(30));
        assert!(w.has("arch-live:Since 30 days ago: 2 new, 1 changed, 1 removed."));
    }

    // ------------------------------------------------------------------ the frame, rows, menu
    // and badges (wave 4 fixes)

    /// The window of the app's default size and of a window 1,728 x 1,117 px, as the view
    /// gets them (the window less the title bar, the toolbar and the status bar).
    const WIDE_VIEW: (f32, f32) = (1728.0, 1117.0 - (900.0 - 738.0));

    /// The Since menu's width (`sizes::SINCE_MENU_WIDTH`).
    const SINCE_MENU_WIDTH: f32 = 340.0;

    /// A badge's height at 100 % (ui-spec.md section 15.3).
    const BADGE_HEIGHT: f32 = 16.0;

    /// The least scale of a card's badge with its word (`sizes::BADGE_MIN_SCALE`).
    const BADGE_MIN_SCALE: f64 = 0.85;

    /// The least scale of a card's badge at the Marks level (`sizes::BADGE_MARK_MIN_SCALE`).
    const BADGE_MARK_MIN_SCALE: f64 = 0.60;

    /// The bounds of the four parts of the frame.
    fn frame(w: &mut Win<'_>) -> [Bounds<Pixels>; 4] {
        ["arch-head", "arch-bar", "arch-canvas", "arch-legend"].map(|s| w.bounds(s))
    }

    #[gpui::test]
    fn the_frame_keeps_its_size_when_since_changes(cx: &mut TestAppContext) {
        let bridge = FakeBridge::new();
        history(&mut bridge.lock(), &demo_baselines(DEMO_NOW));
        let mut w = shop_with(cx, bridge);
        w.store.set_arch_diagram(Diagram::Containers);
        w.settle();
        w.calm();
        for (width, height) in [DEFAULT_VIEW, WIDE_VIEW] {
            w.resize(width, height);
            w.since(Since::DaysAgo(30));
            w.calm();
            assert!(matches!(w.v().baseline, BaselineState::Ready { .. }));
            let ready = frame(&mut w);
            let check = |w: &mut Win<'_>, what: &str| {
                let now = frame(w);
                assert_eq!(now, ready, "{width} px, {what}: the frame moved");
            };
            w.since(Since::Nothing);
            w.calm();
            check(&mut w, "Since nothing");
            w.bridge().lock().architecture.hold_at = true;
            w.since(Since::DaysAgo(7));
            assert_eq!(w.v().baseline, BaselineState::Loading);
            check(&mut w, "a baseline being read");
            let held = w.bridge().lock().architecture.at_held.len();
            w.bridge().release_architecture_at(held - 1);
            w.bridge().lock().architecture.hold_at = false;
            w.settle();
            w.calm();
            check(&mut w, "a baseline ready");
            w.since(Since::Tag("v1.2.0".to_owned()));
            w.calm();
            assert!(matches!(w.v().baseline, BaselineState::Ready { .. }));
            check(&mut w, "a tag");
            w.since(Since::DaysAgo(90));
            w.calm();
            assert!(matches!(w.v().baseline, BaselineState::Unavailable(_)));
            check(&mut w, "a baseline that is not available");
        }
    }

    #[gpui::test]
    fn the_first_frame_after_a_change_of_since_leaves_the_cards_where_they_were(
        cx: &mut TestAppContext,
    ) {
        let mut w = calm_demo(cx, Diagram::Containers);
        assert!(w.v().motion);
        w.resize(DEFAULT_VIEW.0, DEFAULT_VIEW.1);
        w.since(Since::Nothing);
        w.calm();
        let api = w.part("api");
        let before = w.bounds(&format!("arch-card-{api}"));
        w.since(Since::DaysAgo(30));
        assert!(w.v().transition.is_some(), "a transition runs");
        let after = w.bounds(&format!("arch-card-{api}"));
        assert_eq!(after, before, "the api's card jumped in the first frame");
    }

    #[gpui::test]
    fn the_since_button_cuts_its_choice_and_never_its_count(cx: &mut TestAppContext) {
        let long = format!("release-{}", "x".repeat(72));
        assert_eq!(long.chars().count(), 80);
        let mut baselines = demo_baselines(DEMO_NOW);
        let commit = baselines.tags[0].commit.clone();
        baselines.tags.insert(
            0,
            gitaverse_ui_model::architecture::ArchTag {
                name: long.clone(),
                commit,
            },
        );
        let bridge = FakeBridge::new();
        history(&mut bridge.lock(), &baselines);
        let mut w = shop_with(cx, bridge);
        w.store.set_arch_diagram(Diagram::Containers);
        w.settle();
        w.calm();
        for (width, height) in [DEFAULT_VIEW, WIDE_VIEW, (1000.0, 738.0)] {
            w.resize(width, height);
            w.click("button-arch-since");
            w.click(&format!("menu-item-arch-since-tag-{long}"));
            assert_eq!(w.v().since, Since::Tag(long.clone()));
            w.calm();
            assert!(w.has(&format!("arch-since-label:{}", since_label(&w.v()))));
            let head = w.bounds("arch-head");
            let controls = w.bounds("arch-head-controls");
            let tail = w.bounds("arch-since-tail");
            let choice = w.bounds("arch-since-head");
            let button = w.bounds("button-arch-since");
            assert!(inside(controls, head), "{width}: the controls in the head");
            assert!(inside(tail, controls), "{width}: the count whole");
            assert!(inside(tail, button), "{width}: the count in its button");
            assert!(
                inside(choice, button),
                "{width}: the choice is cut to its button"
            );
            for other in [
                "icon-button-arch-refresh",
                "button-arch-save",
                "button-arch-export",
            ] {
                let b = w.bounds(other);
                assert!(inside(b, controls), "{width}: {other} whole");
                assert!(!b.intersects(&button), "{width}: {other} beside Since");
            }
            w.since(Since::DaysAgo(30));
            w.calm();
        }
    }

    #[gpui::test]
    fn an_outline_row_never_draws_outside_itself(cx: &mut TestAppContext) {
        let long = |head: &str| format!("{head}-{}", "q".repeat(79 - head.len()));
        let mut model = demo_model();
        let mut head = gitaverse_ui_model::architecture::demo_head_model();
        for m in [&mut model, &mut head] {
            for c in &mut m.containers {
                if &*c.name == "worker" || &*c.name == "RabbitMQ" {
                    c.name = Arc::from(long(&c.name));
                }
            }
        }
        let bridge = FakeBridge::new();
        {
            let mut b = bridge.lock();
            history(&mut b, &demo_baselines(DEMO_NOW));
            let a = &mut b.architecture;
            a.discoveries.insert(SHOP.to_owned(), Ok(found(model)));
            let at = demo_baselines(DEMO_NOW).head.unwrap();
            a.at.insert(
                (SHOP.to_owned(), "HEAD".to_owned()),
                Ok(ArchBaseline {
                    model: Arc::new(head),
                    oid: at.oid,
                    time_ms: at.time_ms,
                }),
            );
        }
        let mut w = shop_with(cx, bridge);
        w.store.set_arch_diagram(Diagram::Containers);
        w.settle();
        w.calm();
        let worker = w.id_of(&long("worker"));
        let mq = w.id_of(&long("RabbitMQ"));
        assert!(
            w.node(&long("worker")).age.is_some(),
            "the worker has an age"
        );
        let mq_age = w.node(&long("RabbitMQ")).age.expect("the queue's age");
        assert_eq!(mq_age.chip, "not committed");
        // Windows whose outline is 256 px wide (its widest) and 247 px wide.
        for (width, height) in [DEFAULT_VIEW, WIDE_VIEW, (1300.0, 738.0)] {
            w.resize(width, height);
            let panel = w.bounds("split-start");
            for id in [&worker, &mq] {
                let row = w.bounds(&format!("arch-outline-{id}"));
                assert!(inside(row, panel), "{width}: the row {row:?} in {panel:?}");
                let badge = w.bounds(&format!("arch-outline-{id}-badge-NEW"));
                assert!(
                    inside(badge, row),
                    "{width}: {id}'s badge {badge:?} in {row:?}"
                );
                let dot = w.bounds(&format!("arch-outline-{id}-age-dot"));
                assert!(
                    inside(dot, row),
                    "{width}: {id}'s age dot {dot:?} in {row:?}"
                );
                assert!(dot.origin.x >= badge.origin.x + badge.size.width);
            }
        }
    }

    #[gpui::test]
    fn the_since_menu_is_wide_enough_and_an_unavailable_entry_is_inert(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        w.click("button-arch-since");
        let menu = w.bounds("arch-since-menu");
        assert!(near(menu.size.width, SINCE_MENU_WIDTH), "{menu:?}");
        let before = (w.v().since, w.v().baseline, w.v().menu);
        w.click("menu-item-arch-since-days-90");
        assert_eq!((w.v().since, w.v().baseline, w.v().menu), before);
        // Its neighbours still choose.
        w.click("menu-item-arch-since-days-7");
        assert_eq!(w.v().since, Since::DaysAgo(7));
    }

    #[gpui::test]
    fn a_removed_part_has_a_thin_border(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        for (title, width) in [
            ("Mailgun", "1.00"),
            ("api", "1.00"),
            ("worker", "1.50"),
            ("Redis", "1.50"),
        ] {
            let key = w.part(title);
            assert!(
                w.has(&format!("arch-card-{key}-border-width-{width}")),
                "{title}: {width}"
            );
        }
        let mailgun = w.part("Mailgun");
        w.click(&format!("arch-card-{mailgun}"));
        w.calm();
        assert!(w.has(&format!("arch-card-{mailgun}-border-width-2.00")));
    }

    #[gpui::test]
    fn a_border_keeps_its_width_below_100_percent(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        assert!(w.drawn_zoom() < 1.0, "the fitted zoom is under 100 %");
        for (title, painted) in [
            ("api", "1.00"),
            ("Mailgun", "1.00"),
            ("worker", "1.50"),
            ("Redis", "1.50"),
        ] {
            let key = w.part(title);
            assert!(
                w.has(&format!("arch-card-{key}-border-painted-{painted}")),
                "{title}: {painted}"
            );
        }
        let api = w.part("api");
        w.click(&format!("arch-card-{api}"));
        w.calm();
        assert!(w.drawn_zoom() < 1.0);
        assert!(w.has(&format!("arch-card-{api}-selected")));
        assert!(w.has(&format!("arch-card-{api}-border-painted-2.00")));
        w.store.select_arch_element(None);
        w.store.set_arch_zoom(1.5);
        w.calm();
        assert!((w.drawn_zoom() - 1.5).abs() < 1e-6);
        assert!(w.has(&format!("arch-card-{api}-border-painted-1.50")));
        assert!(w.has(&format!("arch-card-{api}-border-width-1.00")));
    }

    #[gpui::test]
    fn an_inferred_part_is_outlined_with_the_links_dashes(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let worker = w.part("worker");
        let api = w.part("api");
        assert!(
            w.has(&format!("arch-card-{worker}-outline-dashed")),
            "approximate"
        );
        assert!(!w.has(&format!("arch-card-{api}-outline-dashed")), "exact");
        w.store.set_arch_diagram(Diagram::Context);
        w.calm();
        let customer = w.part("Customer");
        assert!(
            w.has(&format!("arch-card-{customer}-outline-dashed")),
            "a guess"
        );
        // The outlines are built at paint, never as the links' paths: a hover that repaints
        // them builds no path.
        let paths = w.count(ArchitectureView::paths_built);
        w.store.set_arch_hover(Some(w.id_of("Customer")));
        w.settle();
        w.store.set_arch_hover(None);
        w.settle();
        assert_eq!(w.count(ArchitectureView::paths_built), paths);
    }

    #[gpui::test]
    fn a_hovered_card_takes_the_muted_border_from_the_state(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let t = theme_now(&mut w);
        let muted = format!("{}-{:.2}", tag(t.muted), t.muted.a);
        let line2 = format!("{}-{:.2}", tag(t.line2), t.line2.a);
        let api = w.part("api");
        assert!(w.has(&format!("arch-card-{api}-border-{line2}")));
        // A hover that comes through the store, not the pointer.
        w.store.set_arch_hover(Some(w.id_of("api")));
        w.settle();
        assert!(w.has(&format!("arch-card-{api}-border-{muted}")));
        w.store.set_arch_hover(None);
        w.settle();
        assert!(w.has(&format!("arch-card-{api}-border-{line2}")));
        // The keyboard's part while the canvas has the focus.
        let postgres = w.part("PostgreSQL");
        w.focus_canvas();
        w.store.set_arch_cursor(Some(w.id_of("PostgreSQL")));
        w.settle();
        assert!(w.v().canvas_focus);
        assert!(w.has(&format!("arch-card-{postgres}-border-{muted}")));
        assert!(w.has(&format!("arch-card-{api}-border-{line2}")));
        // A new, a selected and a removed card keep their colour while hovered.
        let worker = w.part("worker");
        w.store.set_arch_hover(Some(w.id_of("worker")));
        w.settle();
        assert!(w.has(&format!("arch-card-{worker}-border-{}-1.00", tag(t.add))));
        let mailgun = w.part("Mailgun");
        w.store.set_arch_hover(Some(w.id_of("Mailgun")));
        w.settle();
        assert!(w.has(&format!("arch-card-{mailgun}-border-{}-0.75", tag(t.del))));
        w.store.select_arch_element(Some(w.id_of("api")));
        w.store.set_arch_hover(Some(w.id_of("api")));
        w.settle();
        assert!(w.has(&format!(
            "arch-card-{api}-border-{}-{:.2}",
            tag(t.accent),
            t.accent.a
        )));
    }

    #[gpui::test]
    fn a_stepped_back_card_has_no_glow(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let layout = w.layout();
        let young: Vec<(String, f32)> = layout
            .nodes
            .iter()
            .filter_map(|n| Some((n.key.clone(), n.age.as_ref()?.step?.glow())))
            .collect();
        assert!(!young.is_empty());
        for (key, glow) in &young {
            assert!(w.has(&format!("arch-card-{key}-glow-{glow:.2}")), "{key}");
        }
        // Pointing at the web app steps back the parts it does not touch.
        let web = w.part("web");
        w.hover(&format!("arch-card-{web}"));
        w.calm();
        let mut stepped = 0;
        for (key, glow) in &young {
            if w.has(&format!("arch-card-{key}-stepped")) {
                stepped += 1;
                assert!(w.opacity(key) < 0.6, "{key} steps back");
                assert!(
                    !w.has(&format!("arch-card-{key}-glow-{glow:.2}")),
                    "{key}: no glow while it steps back"
                );
            }
        }
        assert!(stepped > 0, "a fairly new card steps back");
        w.leave();
        w.calm();
        for (key, glow) in &young {
            assert!(w.has(&format!("arch-card-{key}-glow-{glow:.2}")), "{key}");
        }
    }

    #[gpui::test]
    fn a_badge_never_goes_under_its_least_size(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let fitted = w.drawn_zoom();
        let worker = w.part("worker");
        let badge = format!("arch-card-{worker}-badge-NEW-1.00");
        for zoom in [1.0, 0.64, 0.5, 0.35] {
            w.store.set_arch_zoom(zoom);
            w.calm();
            let drawn = w.drawn_zoom();
            assert!((drawn - zoom).abs() < 1e-6, "{zoom}: drawn at {drawn}");
            let least = if level_of_detail(zoom) == Lod::Marks {
                BADGE_MARK_MIN_SCALE
            } else {
                BADGE_MIN_SCALE
            };
            let scale = zoom.max(least);
            assert!(
                w.has(&format!("arch-card-{worker}-badge-scale-{scale:.2}")),
                "{zoom}: the badge at {scale}"
            );
            #[expect(clippy::cast_possible_truncation, reason = "a badge's height")]
            let (high, inside_card) = (
                BADGE_HEIGHT * scale as f32,
                BADGE_HEIGHT * zoom as f32 / 2.0,
            );
            let b = w.bounds(&badge);
            let card = w.bounds(&format!("arch-card-{worker}"));
            assert!(near(b.size.height, high), "{zoom}: {b:?}, want {high} high");
            // The badge is a child of the frame, which has no border: its reach into the card is
            // measured from the card's outer top edge.
            let reach = f32::from(b.origin.y + b.size.height - card.origin.y);
            assert!(
                (reach - inside_card).abs() < 0.6,
                "{zoom}: reaches {reach} into the card, want {inside_card}"
            );
        }
        // At the fitted zoom and at 40 %, no badge covers another card or a lane's heading.
        for zoom in [fitted, 0.40] {
            w.store.set_arch_zoom(zoom);
            w.calm();
            let layout = w.layout();
            let cards: Vec<(String, Bounds<Pixels>)> = layout
                .nodes
                .iter()
                .map(|n| (n.key.clone(), w.bounds(&format!("arch-card-{}", n.key))))
                .collect();
            let heads: Vec<Bounds<Pixels>> = (0..layout.lanes.len())
                .filter_map(|i| w.window.debug_bounds(leak(&format!("arch-lane-{i}"))))
                .collect();
            assert!(!heads.is_empty(), "the lanes' headings");
            for n in &layout.nodes {
                let Some(s) = n.status else { continue };
                let word = gitaverse_ui_model::architecture::status_word(s);
                let b = w.bounds(&format!("arch-card-{}-badge-{word}-1.00", n.key));
                for (key, c) in &cards {
                    if *key != n.key {
                        assert!(!b.intersects(c), "{zoom}: {}'s badge covers {key}", n.title);
                    }
                }
                for h in &heads {
                    assert!(
                        !b.intersects(h),
                        "{zoom}: {}'s badge covers a heading",
                        n.title
                    );
                }
            }
        }
    }

    #[gpui::test]
    fn the_rows_of_the_list_of_changes_say_their_kind(cx: &mut TestAppContext) {
        let mut w = calm_demo(cx, Diagram::Containers);
        let list = gitaverse_ui_model::architecture::changes_list(&w.v(), w.store.now_ms())
            .expect("a list of changes");
        let rows: Vec<_> = list.groups.iter().flat_map(|g| g.rows.iter()).collect();
        assert!(rows.len() >= 4);
        for r in &rows {
            assert!(!r.kind.is_empty(), "{}", r.name);
            assert!(
                w.has(&format!("arch-details-change-{}-kind:{}", r.id, r.kind)),
                "{}: {}",
                r.name,
                r.kind
            );
        }
        w.click("tab-arch-tab-overview");
        for r in &rows {
            assert!(
                w.has(&format!("arch-overview-change-{}-kind:{}", r.id, r.kind)),
                "{}",
                r.name
            );
        }
    }
}

// ------------------------------------------------------------------ the owner's decisions of 2026-12-17

/// The demo repository's Architecture as it opens: the outline closed (decision D3).
fn demo_as_it_opens(cx: &mut TestAppContext) -> Win<'_> {
    let mut w = open(cx, None);
    w.store.open_demo();
    w.store.show_architecture();
    w.settle();
    assert_eq!(w.v().status, ArchStatus::Ready);
    w
}

#[gpui::test]
fn the_outline_is_not_drawn_as_architecture_opens_and_is_after_ctrl_j(cx: &mut TestAppContext) {
    use gitaverse_ui_model::keyboard::{KeyInput, handle_key};

    let mut w = demo_as_it_opens(cx);
    w.store.set_arch_diagram(Diagram::Containers);
    w.settle();
    let left = w.store.state().left_open;
    assert!(!w.v().outline_open);
    assert!(!w.has("arch-outline-head"));
    assert!(w.has("arch-details-head"));
    let narrow = w.canvas_size().0;
    handle_key(&w.store, &KeyInput::new("j").ctrl());
    w.settle();
    assert!(w.v().outline_open);
    assert!(w.has("arch-outline-head"));
    assert!(w.canvas_size().0 < narrow, "the outline takes its room");
    assert_eq!(w.store.state().left_open, left);
    handle_key(&w.store, &KeyInput::new("j").ctrl());
    w.settle();
    assert!(!w.has("arch-outline-head"));
    assert_eq!(w.store.state().left_open, left);
}

#[gpui::test]
fn at_the_smallest_zoom_every_card_draws_its_name_at_9_px_inside_its_bounds(
    cx: &mut TestAppContext,
) {
    use gitaverse_ui_model::ARCH_ZOOM_MIN;

    for diagram in [Diagram::Containers, Diagram::Components] {
        let mut w = demo_on(cx, diagram);
        w.store.set_arch_motion(false);
        w.store.set_arch_zoom(ARCH_ZOOM_MIN);
        w.settle();
        assert!((w.drawn_zoom() - ARCH_ZOOM_MIN).abs() < 1e-9);
        assert_eq!(level_of_detail(ARCH_ZOOM_MIN), Lod::Marks);
        for n in &w.layout().nodes {
            let key = &n.key;
            assert!(w.has(&format!("arch-card-{key}-lod-marks")), "{key}");
            assert_eq!(w.font_of(&format!("arch-card-{key}-name")), "9.00", "{key}");
            let card = w.bounds(&format!("arch-card-{key}"));
            let title = w.bounds(&format!("arch-card-{key}-title"));
            assert!(inside(title, card), "{key}'s name {title:?} in {card:?}");
            assert!(
                f32::from(title.size.height) >= 9.0,
                "{key}'s name row is a line high"
            );
            // The rest of the card stays left out.
            assert!(!w.has(&format!("arch-card-{key}-kind")), "{key}");
        }
    }
}

#[gpui::test]
fn above_the_full_zoom_the_name_keeps_its_zoomed_size(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    w.store.set_arch_zoom(1.0);
    w.settle();
    let key = w.part("api");
    assert_eq!(w.font_of(&format!("arch-card-{key}-name")), "12.50");
}

/// The demo model with `n` more containers, each calling the api: a busy picture.
fn busy(n: usize) -> ArchModel {
    let mut m = with_containers(n);
    let api = ElementId::container("services/api", "api");
    let template = m.relations.first().cloned().expect("a relation");
    for c in m.containers.clone() {
        if !c.name.starts_with("svc-") {
            continue;
        }
        let mut r = template.clone();
        r.kind = gitaverse_ui_model::architecture::RelationKind::Calls;
        r.id = ElementId::relation(&c.id, &api, r.kind, None);
        r.from = c.id.clone();
        r.to = api.clone();
        m.relations.push(r);
    }
    // The model's canonical order of relations.
    m.relations.sort_by(|a, b| a.id.cmp(&b.id));
    m
}

#[gpui::test]
fn in_a_busy_picture_the_links_rest_at_half_strength_and_a_hovered_parts_come_up(
    cx: &mut TestAppContext,
) {
    let mut w = shop(cx, Some(found(busy(41))));
    w.store.set_arch_diagram(Diagram::Containers);
    w.store.set_arch_motion(false);
    w.settle();
    let layout = w.layout();
    assert!(layout.edges.len() > 40, "{} links", layout.edges.len());
    let view = w.view.clone();
    let link = |w: &mut Win<'_>, key: &str| {
        let key = key.to_owned();
        w.window.update(|_, cx| {
            view.read(cx)
                .diagram()
                .read(cx)
                .link_opacity(&key)
                .unwrap_or_else(|| panic!("no link {key}"))
        })
    };
    for e in &layout.edges {
        assert!(near_f(link(&mut w, &e.key), 0.5), "{} at rest", e.key);
    }
    // Pointing at a part brings its own links up; the others step back.
    let svc = w.part("svc-0007");
    let api = w.part("api");
    let i = layout.nodes.iter().position(|n| n.key == svc).unwrap();
    let a = layout.nodes.iter().position(|n| n.key == api).unwrap();
    let own = layout
        .edges
        .iter()
        .find(|e| e.from == i && e.to == a)
        .unwrap()
        .key
        .clone();
    w.hover(&format!("arch-card-{svc}"));
    assert_eq!(w.v().hover, Some(w.id_of("svc-0007")));
    assert!(near_f(link(&mut w, &own), 1.0));
    let other = layout
        .edges
        .iter()
        .find(|e| e.from != i && e.to != i)
        .unwrap()
        .key
        .clone();
    assert!(near_f(
        link(&mut w, &other),
        gitaverse_ui_model::architecture::EDGE_STEPPED
    ));
    w.leave();
    assert!(near_f(link(&mut w, &own), 0.5));
}

#[gpui::test]
fn the_since_button_carries_its_tooltip(cx: &mut TestAppContext) {
    use gitaverse_ui_model::architecture::{Since, since_tooltip};

    let mut w = demo(cx);
    let tip = since_tooltip(&w.v()).expect("a count");
    assert_eq!(tip, "4 changes in all diagrams");
    assert!(w.has(&format!("arch-since-tooltip:{tip}")));
    w.store.set_arch_diagram(Diagram::Containers);
    w.settle();
    let tip = since_tooltip(&w.v()).expect("a count");
    assert!(tip.starts_with("4 changes in all diagrams; this one shows "));
    assert!(w.has(&format!("arch-since-tooltip:{tip}")));
    // Pointing at the button shows it after the delay.
    assert!(!w.has("tooltip"));
    w.hover("button-arch-since");
    w.window
        .executor()
        .advance_clock(gitaverse_ui_theme::widgets::TOOLTIP_DELAY);
    w.settle();
    assert!(w.has("tooltip"));
    // No count, no tooltip.
    w.leave();
    w.store.set_arch_since(Since::Nothing);
    w.settle();
    assert_eq!(since_tooltip(&w.v()), None);
    assert!(
        !w.has(&format!("arch-since-tooltip:{tip}")),
        "no tooltip without a count"
    );
}

#[gpui::test]
fn the_back_button_clears_the_selection_and_gives_the_canvas_the_keyboard(cx: &mut TestAppContext) {
    use gitaverse_ui_model::architecture::{BACK_TO_CHANGES_LABEL, details_back_label};

    let mut w = demo_on(cx, Diagram::Containers);
    let stripe = w.id_of("Stripe");
    w.store.select_arch_element(Some(stripe));
    w.settle();
    assert_eq!(details_back_label(&w.v()), BACK_TO_CHANGES_LABEL);
    assert!(w.has("button-arch-details-back"));
    let back = w.bounds("button-arch-details-back");
    let details = w.bounds("arch-details-content");
    assert!(inside(back, details), "the button is on screen");
    w.click("button-arch-details-back");
    assert_eq!(w.v().selection, None);
    let view = w.view.clone();
    let focused = w.window.update(|window, cx| {
        view.read(cx)
            .diagram()
            .read(cx)
            .focus_handle()
            .is_focused(window)
    });
    assert!(focused, "the canvas has the keyboard");
    assert!(w.v().canvas_focus);
    assert!(!w.has("button-arch-details-back"));
}

#[gpui::test]
fn the_hint_shows_at_the_bottom_left_clear_of_the_corner_controls(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    assert!(!w.v().hint_dismissed);
    let hint = w.bounds("arch-hint");
    let canvas = w.bounds("arch-canvas");
    let zoom = w.bounds("arch-zoom");
    assert!(near(
        hint.origin.x,
        f32::from(canvas.origin.x) + CORNER_INSET
    ));
    assert!(near(
        hint.origin.y + hint.size.height,
        f32::from(canvas.origin.y + canvas.size.height) - CORNER_INSET
    ));
    assert!(
        hint.origin.x + hint.size.width < zoom.origin.x,
        "clear of the corner controls: {hint:?} {zoom:?}"
    );
    // A store action that is not a use of the canvas keeps it.
    w.store.select_arch_element(Some(w.id_of("api")));
    w.store.arch_zoom_in();
    w.settle();
    assert!(w.has("arch-hint"));
    // Too narrow to show it whole beside the controls: it is not drawn at all.
    w.resize(900.0, 900.0);
    assert!(!w.has("arch-hint"));
    assert!(!w.v().hint_dismissed);
}

#[gpui::test]
fn the_hint_goes_after_a_press_on_the_canvas(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    assert!(w.has("arch-hint"));
    let c = w.bounds("arch-canvas");
    let at = point(c.origin.x + px(20.0), c.origin.y + px(20.0));
    w.window
        .simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    w.window
        .simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    w.settle();
    assert!(w.v().hint_dismissed);
    assert!(!w.has("arch-hint"));
}

#[gpui::test]
fn the_hint_goes_after_a_key_on_the_canvas(cx: &mut TestAppContext) {
    let mut w = demo_on(cx, Diagram::Containers);
    assert!(w.has("arch-hint"));
    w.focus_canvas();
    assert!(w.has("arch-hint"), "the focus alone is no use");
    w.keys("right");
    assert!(w.v().hint_dismissed);
    assert!(!w.has("arch-hint"));
}

#[gpui::test]
fn the_hint_goes_after_a_pinch_and_a_pinch_zooms_around_its_centre(cx: &mut TestAppContext) {
    use gpui::PinchEvent;

    let mut w = demo_on(cx, Diagram::Containers);
    w.store.set_arch_motion(false);
    w.settle();
    assert!(w.has("arch-hint"));
    let z0 = w.drawn_zoom();
    let (ox, oy) = w.drawn_offset();
    let c = w.bounds("arch-canvas");
    let p = (220.0_f32, 160.0_f32);
    w.window.simulate_event(PinchEvent {
        position: point(c.origin.x + px(p.0), c.origin.y + px(p.1)),
        delta: 0.25,
        modifiers: Modifiers::none(),
        phase: TouchPhase::Moved,
    });
    w.settle();
    assert!(w.v().hint_dismissed);
    assert!(!w.has("arch-hint"));
    let z1 = w.drawn_zoom();
    assert!((z1 - z0 * 1.25).abs() < 1e-6, "{z0} → {z1}");
    assert!(w.user_moved());
    // The point under the pinch stays where it was.
    let (nx, ny) = w.drawn_offset();
    #[expect(clippy::cast_possible_truncation, reason = "canvas coordinates")]
    let before = ((p.0 - ox) / z0 as f32, (p.1 - oy) / z0 as f32);
    #[expect(clippy::cast_possible_truncation, reason = "canvas coordinates")]
    let after = ((p.0 - nx) / z1 as f32, (p.1 - ny) / z1 as f32);
    assert!(
        (before.0 - after.0).abs() < 0.05 && (before.1 - after.1).abs() < 0.05,
        "{before:?} {after:?}"
    );
    // Pinched far out, the zoom stops at its floor, as the wheel's does.
    for _ in 0..20 {
        w.window.simulate_event(PinchEvent {
            position: point(c.origin.x + px(p.0), c.origin.y + px(p.1)),
            delta: -0.5,
            modifiers: Modifiers::none(),
            phase: TouchPhase::Moved,
        });
    }
    w.settle();
    assert!((w.v().zoom - gitaverse_ui_model::ARCH_ZOOM_MIN).abs() < 1e-9);
}

#[gpui::test]
fn the_live_region_draws_its_sentence_only_where_it_fits_whole(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let text = w.v().announce;
    assert!(!text.is_empty());
    let node = format!("arch-live:{text}");
    w.resize(2600.0, 900.0);
    assert!(w.has(&node));
    assert!(w.has("arch-live-drawn"), "a wide window draws it");
    assert!(!w.has("arch-live-hidden"));
    w.resize(1100.0, 900.0);
    assert!(w.has(&node), "the node and its name stay");
    assert!(
        w.has("arch-live-hidden"),
        "a narrow window leaves it to screen readers"
    );
    assert!(!w.has("arch-live-drawn"));
}
