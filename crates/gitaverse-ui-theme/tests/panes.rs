//! The panels around the graph and their dividers on GPUI's headless test platform: the
//! automatic sizes, the limits, dragging, double-click, the keys, the Tab order, and that a
//! drag reaches the store once.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use gitaverse_kernel::Release;
use gitaverse_testing::FakeClock;
use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_model::{AppState, AppStore, StoreDeps, ThemeKind};
use gitaverse_ui_theme::metrics::{frame, layout, scrollbar};
use gitaverse_ui_theme::widgets::{Button, Pane, SplitPane, StackPane, hide_panel_button};
use gitaverse_ui_theme::{StoreHandle, set_theme, theme};
use gpui::{
    AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    ParentElement as _, Pixels, Point, Render, Styled as _, TestAppContext, VisualTestContext,
    Window, div, point, px, size,
};

/// The least height the test's graph keeps.
const GRAPH_MIN: Pixels = px(180.0);
const WINDOW: (f32, f32) = (1512.0, 800.0);

/// A workspace of plain boxes, each with one button.
struct Workspace {
    store: Entity<StoreHandle>,
    graph: Pixels,
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let store = Arc::clone(self.store.read(cx).store());
        let s = store.state();
        let t = *theme(cx);
        let button = |id: &'static str| div().child(Button::new(id, "Button"));
        let graph = div()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .flex_shrink(1.0)
            .min_h_0()
            .child(div().flex_none().h(frame::PANE_HEAD).child(button("graph")))
            .child(
                div()
                    .debug_selector(|| "graph-area".to_owned())
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .min_h_0()
                    .h(self.graph),
            );
        let mut stack = StackPane::new("main", graph, GRAPH_MIN);
        if s.bottom_open {
            stack = stack.below(Pane::new(&store, Panel::Bottom, button("bottom")));
        }
        let mut split = SplitPane::new("workspace", stack);
        if s.left_open {
            split = split.start(Pane::new(
                &store,
                Panel::Left,
                button("left").child(hide_panel_button(&store, Panel::Left, &t)),
            ));
        }
        if s.right_open {
            split = split.end(Pane::new(&store, Panel::Right, button("right")));
        }
        div().size_full().child(split)
    }
}

struct Win<'a> {
    cx: &'a mut VisualTestContext,
    store: Arc<AppStore>,
    view: Entity<Workspace>,
    /// The left panel's chosen width each time it changed in the store.
    widths: Arc<Mutex<Vec<Option<f32>>>>,
    /// Keeps `widths` up to date until the test ends.
    _watch: Release,
}

fn open(cx: &mut TestAppContext) -> Win<'_> {
    cx.update(|cx| {
        gpui_component::init(cx);
        set_theme(cx, ThemeKind::Dark);
    });
    let store = AppStore::with_state(
        AppState::start_screen(),
        StoreDeps {
            clock: Arc::new(FakeClock::new()),
            bridge: None,
            spawn: Arc::new(|_| {}),
        },
    );
    let widths: Arc<Mutex<Vec<Option<f32>>>> = Arc::default();
    let (seen, weak) = (Arc::clone(&widths), Arc::downgrade(&store));
    let watch = store.subscribe(move || {
        let Some(store) = weak.upgrade() else { return };
        let width = store.state().left_width;
        let mut seen = seen.lock().unwrap();
        if seen.last() != Some(&width) {
            seen.push(width);
        }
    });
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let (view, cx) = cx.add_window_view(|_, cx| {
        cx.observe(&handle, |_, _, cx| cx.notify()).detach();
        Workspace {
            store: handle,
            graph: px(2_000.0),
        }
    });
    let mut win = Win {
        cx,
        store,
        view,
        widths,
        _watch: watch,
    };
    win.resize(WINDOW.0, WINDOW.1);
    win
}

impl Win<'_> {
    fn resize(&mut self, width: f32, height: f32) {
        self.cx.simulate_resize(size(px(width), px(height)));
        self.cx.run_until_parked();
    }

    fn bounds(&mut self, selector: &'static str) -> Bounds<Pixels> {
        self.cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("no element {selector}"))
    }

    fn width(&mut self, selector: &'static str) -> f32 {
        f32::from(self.bounds(selector).size.width)
    }

    fn height(&mut self, selector: &'static str) -> f32 {
        f32::from(self.bounds(selector).size.height)
    }

    fn set(&mut self, panel: Panel, size: f32) {
        self.store.set_panel_size(panel, Some(size));
        self.cx.run_until_parked();
    }

    fn down(&mut self, at: Point<Pixels>, click_count: usize) {
        self.cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
    }

    fn up(&mut self, at: Point<Pixels>, click_count: usize) {
        self.cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
        });
        self.cx.run_until_parked();
    }

    fn move_to(&mut self, at: Point<Pixels>) {
        self.cx
            .simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        self.cx.run_until_parked();
    }

    /// Drags a divider by `by` in ten steps and releases it.
    fn drag(&mut self, grip: &'static str, by: (f32, f32)) {
        let from = self.bounds(grip).center();
        self.down(from, 1);
        for step in 1_u8..=10 {
            let part = f32::from(step) / 10.0;
            self.move_to(from + point(px(by.0 * part), px(by.1 * part)));
        }
        self.up(from + point(px(by.0), px(by.1)), 1);
    }

    fn press(&mut self, key: &str) {
        let keystroke = Keystroke::parse(key).unwrap();
        self.cx.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        self.cx.simulate_event(KeyUpEvent { keystroke });
        self.cx.run_until_parked();
    }

    fn tab(&mut self) {
        self.cx.update(Window::focus_next);
        self.cx.run_until_parked();
    }

    /// Presses Tab `n` times.
    fn tabs(&mut self, n: usize) {
        for _ in 0..n {
            self.tab();
        }
    }

    fn chosen(&self, panel: Panel) -> Option<f32> {
        self.store.state().panel_size(panel)
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 0.5
}

#[gpui::test]
fn without_a_chosen_size_the_panels_are_as_wide_as_the_window_says(cx: &mut TestAppContext) {
    let mut win = open(cx);
    win.resize(1280.0, 800.0);
    // 1280 px: 19vw = 243.2 px, 27vw = 345.6 px. Layout snaps edges to whole device pixels.
    let (start, end) = (win.width("split-start"), win.width("split-end"));
    assert!(near(start, 243.2), "{start}");
    assert!(near(end, 345.6), "{end}");
    let main = win.width("split-main");
    assert!(near(start + main + end, 1280.0));
    win.resize(960.0, 700.0);
    assert!(near(win.width("split-start"), 182.4));
    assert!(near(win.width("split-end"), 270.0));
}

#[gpui::test]
fn without_a_chosen_height_the_graph_takes_its_rows_up_to_its_share(cx: &mut TestAppContext) {
    let mut win = open(cx);
    // The share is of the whole column; the graph's header comes on top.
    assert!(near(
        win.height("graph-area"),
        800.0 * layout::GRAPH_MAX_HEIGHT
    ));
    win.view.update(win.cx, |v, cx| {
        v.graph = px(200.0);
        cx.notify();
    });
    win.cx.run_until_parked();
    assert!(near(win.height("graph-area"), 200.0), "a few rows");
    assert!(near(win.height("stack-below"), 560.0), "the pane the rest");
}

#[gpui::test]
fn a_drag_follows_the_pointer_and_reaches_the_store_once(cx: &mut TestAppContext) {
    let mut win = open(cx);
    let start = win.width("split-start");
    assert_eq!(start, 256.0);
    let from = win.bounds("divider-grip-left").center();
    win.down(from, 1);
    for dx in [10.0, 25.0, 40.0, 60.0] {
        win.move_to(from + point(px(dx), px(3.0)));
        assert_eq!(win.width("split-start"), start + dx, "with the pointer");
        assert_eq!(win.chosen(Panel::Left), None, "nothing is chosen yet");
    }
    win.up(from + point(px(60.0), px(3.0)), 1);
    assert_eq!(win.chosen(Panel::Left), Some(316.0));
    assert_eq!(win.width("split-start"), 316.0);
    assert_eq!(*win.widths.lock().unwrap(), [Some(316.0)], "once");
    // The pointer moving on without the button changes nothing.
    win.cx.simulate_mouse_move(from, None, Modifiers::none());
    win.cx.run_until_parked();
    assert_eq!(win.width("split-start"), 316.0);
}

#[gpui::test]
fn each_divider_moves_its_own_panel(cx: &mut TestAppContext) {
    let mut win = open(cx);
    win.drag("divider-grip-right", (-50.0, 0.0));
    assert_eq!(win.chosen(Panel::Right), Some(402.0));
    assert_eq!(win.width("split-end"), 402.0);
    assert_eq!(win.width("split-start"), 256.0, "the other one stays");
    let pane = win.height("stack-below");
    win.drag("divider-grip-bottom", (0.0, -40.0));
    assert!(near(win.height("stack-below"), pane + 40.0));
    assert_eq!(win.chosen(Panel::Left), None);
}

#[gpui::test]
fn a_drag_stops_at_the_limits(cx: &mut TestAppContext) {
    let mut win = open(cx);
    win.drag("divider-grip-left", (-250.0, 0.0));
    assert_eq!(win.chosen(Panel::Left), Some(160.0));
    win.drag("divider-grip-left", (900.0, 0.0));
    assert_eq!(win.chosen(Panel::Left), Some(480.0));
    win.drag("divider-grip-right", (300.0, 0.0));
    assert_eq!(win.chosen(Panel::Right), Some(240.0));
    win.drag("divider-grip-right", (-900.0, 0.0));
    assert_eq!(win.chosen(Panel::Right), Some(640.0));
    assert!(win.width("split-main") >= 360.0);
    win.drag("divider-grip-bottom", (0.0, 700.0));
    assert_eq!(win.chosen(Panel::Bottom), Some(120.0));
    assert_eq!(win.height("stack-below"), 120.0);
    win.drag("divider-grip-bottom", (0.0, -700.0));
    assert_eq!(
        win.chosen(Panel::Bottom),
        Some(620.0),
        "the graph keeps 180"
    );
    assert_eq!(win.height("stack-main"), 180.0);
}

#[gpui::test]
fn a_small_window_draws_the_panels_smaller_and_forgets_nothing(cx: &mut TestAppContext) {
    let mut win = open(cx);
    win.set(Panel::Left, 400.0);
    win.set(Panel::Right, 600.0);
    win.set(Panel::Bottom, 500.0);
    assert_eq!(win.width("split-main"), 512.0);
    win.resize(1100.0, 500.0);
    assert_eq!(win.width("split-main"), 360.0, "the graph keeps its width");
    assert_eq!(win.width("split-start"), 160.0);
    assert_eq!(win.width("split-end"), 580.0);
    assert_eq!(win.height("stack-main"), 180.0, "and its height");
    assert_eq!(win.height("stack-below"), 320.0);
    win.resize(960.0, 600.0);
    assert_eq!(win.width("split-main"), 360.0);
    assert_eq!(win.width("split-end"), 440.0);
    win.resize(WINDOW.0, WINDOW.1);
    assert_eq!(win.width("split-start"), 400.0);
    assert_eq!(win.width("split-end"), 600.0);
    assert_eq!(win.height("stack-below"), 500.0);
    assert_eq!(win.chosen(Panel::Left), Some(400.0));
}

/// In a small window the panel under the pointer has the width the pointer gives it; the other
/// one gives way.
#[gpui::test]
fn in_a_small_window_the_dragged_panel_keeps_what_it_got(cx: &mut TestAppContext) {
    let mut win = open(cx);
    win.set(Panel::Left, 300.0);
    win.set(Panel::Right, 640.0);
    win.resize(1100.0, 700.0);
    assert_eq!(win.width("split-start"), 160.0);
    win.drag("divider-grip-left", (100.0, 0.0));
    assert_eq!(win.width("split-start"), 260.0);
    assert_eq!(win.width("split-end"), 480.0);
    assert_eq!(win.width("split-main"), 360.0);
    assert_eq!(win.chosen(Panel::Right), Some(640.0), "not forgotten");
}

#[gpui::test]
fn a_double_click_puts_the_automatic_size_back(cx: &mut TestAppContext) {
    let mut win = open(cx);
    for (panel, grip, size) in [
        (Panel::Left, "divider-grip-left", 300.0),
        (Panel::Right, "divider-grip-right", 500.0),
        (Panel::Bottom, "divider-grip-bottom", 200.0),
    ] {
        win.set(panel, size);
        let at = win.bounds(grip).center();
        win.down(at, 1);
        win.up(at, 1);
        assert_eq!(win.chosen(panel), Some(size), "one click does nothing");
        win.down(at, 2);
        win.up(at, 2);
        assert_eq!(win.chosen(panel), None);
    }
    assert_eq!(win.width("split-start"), 256.0);
}

#[gpui::test]
fn the_keys_resize_the_focused_divider(cx: &mut TestAppContext) {
    let mut win = open(cx);
    // The left panel's button, its hide button, its divider.
    win.tabs(3);
    win.press("right");
    assert_eq!(win.chosen(Panel::Left), Some(272.0));
    win.press("shift-right");
    assert_eq!(win.chosen(Panel::Left), Some(336.0));
    win.press("left");
    assert_eq!(win.width("split-start"), 320.0);
    win.press("home");
    assert_eq!(win.chosen(Panel::Left), Some(160.0));
    win.press("end");
    assert_eq!(win.chosen(Panel::Left), Some(480.0));
    win.press("enter");
    assert_eq!(win.chosen(Panel::Left), None);
    assert_eq!(win.width("split-start"), 256.0);
}

#[gpui::test]
fn tab_reaches_each_divider_after_its_panel(cx: &mut TestAppContext) {
    let mut win = open(cx);
    // left, hide, the left divider, graph, bottom, the bottom divider, right, its divider.
    win.tabs(6);
    win.press("up");
    let height = win.chosen(Panel::Bottom).expect("the bottom divider");
    assert!(height > 120.0);
    win.tabs(2);
    win.press("left");
    assert_eq!(win.chosen(Panel::Right), Some(368.0));
}

#[gpui::test]
fn a_hidden_panel_leaves_neither_a_line_nor_a_tab_stop(cx: &mut TestAppContext) {
    let mut win = open(cx);
    win.store.update(|s| {
        s.left_open = false;
        s.right_open = false;
        s.bottom_open = false;
        true
    });
    win.cx.run_until_parked();
    for gone in [
        "split-start",
        "split-end",
        "stack-below",
        "divider-left",
        "divider-right",
        "divider-bottom",
        "divider-grip-left",
        "divider-grip-right",
        "divider-grip-bottom",
    ] {
        assert_eq!(win.cx.debug_bounds(gone), None, "{gone}");
    }
    assert_eq!(win.width("split-main"), WINDOW.0);
    assert_eq!(win.height("stack-main"), WINDOW.1, "the whole column");
    // The graph's button is the only stop left: Tab comes back to it.
    win.tab();
    let first = win.cx.update(|window, cx| window.focused(cx));
    win.tab();
    let second = win.cx.update(|window, cx| window.focused(cx));
    assert!(first.is_some());
    assert_eq!(first, second);
}

#[gpui::test]
fn the_grip_lies_over_the_line_and_takes_no_room(cx: &mut TestAppContext) {
    let mut win = open(cx);
    let (start, main) = (win.bounds("split-start"), win.bounds("split-main"));
    assert_eq!(start.right(), main.left());
    let grip = win.bounds("divider-grip-left");
    assert_eq!(grip.size.width, layout::DIVIDER_GRIP);
    assert_eq!(grip.center().x, start.right() - px(0.5), "on the line");
    // The graph's scrollbar is at the right divider: its thumb stays free.
    let (end, grip) = (win.bounds("split-end"), win.bounds("divider-grip-right"));
    assert_eq!(grip.size.width, layout::DIVIDER_GRIP);
    assert!(grip.left() < end.left() && grip.right() > end.left() + px(1.0));
    assert!(end.left() - grip.left() < scrollbar::THUMB_INSET);
    let below = win.bounds("stack-below");
    assert_eq!(
        win.bounds("divider-grip-bottom").center().y,
        below.top() + px(0.5)
    );
    assert_eq!(win.bounds("stack-main").bottom(), below.top());
}

/// Pressing a divider is not pressing what lies under it.
#[gpui::test]
fn a_press_on_a_divider_leaves_the_focus_alone(cx: &mut TestAppContext) {
    let mut win = open(cx);
    win.tab();
    let before = win.cx.update(|window, cx| window.focused(cx));
    assert!(before.is_some());
    win.drag("divider-grip-left", (30.0, 0.0));
    assert_eq!(win.cx.update(|window, cx| window.focused(cx)), before);
}

/// A panel hidden while its divider is dragged: the release still ends the drag, also when no
/// other panel of the split is open.
#[gpui::test]
fn hiding_the_panel_during_a_drag_ends_cleanly(cx: &mut TestAppContext) {
    let mut win = open(cx);
    for (right_open, panel, grip, by) in [
        (true, Panel::Left, "divider-grip-left", (40.0, 0.0)),
        (false, Panel::Left, "divider-grip-left", (40.0, 0.0)),
        (true, Panel::Bottom, "divider-grip-bottom", (0.0, -40.0)),
    ] {
        let show = |win: &mut Win<'_>, open: bool| {
            win.store.update(|s| {
                match panel {
                    Panel::Bottom => s.bottom_open = open,
                    Panel::Left | Panel::Right => s.left_open = open,
                }
                s.right_open = right_open;
                true
            });
            win.cx.run_until_parked();
        };
        let drawn = |win: &mut Win<'_>| match panel {
            Panel::Bottom => win.height("stack-below"),
            Panel::Left | Panel::Right => win.width("split-start"),
        };
        win.store.set_panel_size(panel, None);
        show(&mut win, true);
        let start = drawn(&mut win);
        let from = win.bounds(grip).center();
        win.down(from, 1);
        win.move_to(from + point(px(by.0), px(by.1)));
        show(&mut win, false);
        win.up(from, 1);
        let chosen = win.chosen(panel).expect("the size of the drag");
        assert!(near(chosen, start + 40.0), "{grip}: {chosen}");
        show(&mut win, true);
        assert!(near(drawn(&mut win), chosen), "{grip}");
        // The drag is over: a click elsewhere changes nothing.
        let elsewhere = win.bounds("graph-area").center();
        win.down(elsewhere, 1);
        win.up(elsewhere, 1);
        assert_eq!(win.chosen(panel), Some(chosen), "{grip}");
    }
}
