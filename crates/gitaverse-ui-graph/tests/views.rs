//! The Universe on GPUI's headless test platform (`TestAppContext`, rust-coding-standards.md
//! §15.6): the `App.test.tsx` cases this crate owns (`PARITY.md`), driven like a user over the
//! demo repository, plus the graph's own interactions (selection, menus, lanes, pan, wheel and
//! zoom, the store's view hooks, and a 100,000-commit history).
//!
//! The test platform has no text system (text has no width) and no accessibility tree
//! (`gitaverse-ui-theme`'s canary), so these tests check state, geometry and which elements
//! exist; what the tooltip and the count say is checked through the same functions the view
//! renders from.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use gitaverse_testing::FakeClock;
use gitaverse_ui_graph::index::GraphIndex;
use gitaverse_ui_graph::plan::{GraphMetrics, Search};
use gitaverse_ui_graph::tooltip::{TipAnchor, tip_content, tooltip_position};
use gitaverse_ui_graph::{Universe, zoom_label};
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::graph::head_of;
use gitaverse_ui_model::{
    AppState, AppStore, Commit, KeyInput, RightPanelMode, Selection, StoreDeps, ThemeKind,
    handle_key, initial_state,
};
use gitaverse_ui_theme::{StoreHandle, set_theme};
use gpui::{
    AppContext as _, Bounds, Entity, Modifiers, MouseButton, Pixels, ScrollDelta, ScrollWheelEvent,
    TestAppContext, TouchPhase, VisualTestContext, point, px, size,
};

const WIDTH: f32 = 1440.0;
const HEIGHT: f32 = 1600.0;
const SHORT_HEIGHT: f32 = 210.0;

struct Ui<'a> {
    store: Arc<AppStore>,
    view: Entity<Universe>,
    window: &'a mut VisualTestContext,
}

fn store_over(cx: &TestAppContext, state: AppState) -> Arc<AppStore> {
    let executor = cx.executor();
    AppStore::with_state(
        state,
        StoreDeps {
            clock: Arc::new(FakeClock::starting_at(
                Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
                Duration::ZERO,
            )),
            bridge: None,
            spawn: Arc::new(move |future| executor.spawn(future).detach()),
        },
    )
}

/// The demo window (TS `renderApp`): a desktop-sized window showing the Universe.
fn open(cx: &mut TestAppContext) -> Ui<'_> {
    open_with(cx, initial_state(false))
}

/// The demo window made low: the graph area shows about three lanes, so the lanes
/// scroll. It starts at the first one, not where the selected row took it as the window got lower.
fn open_short(cx: &mut TestAppContext) -> Ui<'_> {
    let mut ui = open(cx);
    ui.window.simulate_resize(size(px(WIDTH), px(SHORT_HEIGHT)));
    ui.window.run_until_parked();
    let spot = ui.canvas_spot();
    ui.wheel(spot, 500.0, Modifiers::none());
    assert_eq!(ui.scroll_y(), 0.0);
    ui
}

fn open_with(cx: &mut TestAppContext, state: AppState) -> Ui<'_> {
    cx.update(|cx| {
        gpui_component::init(cx);
        set_theme(cx, ThemeKind::Dark);
    });
    let store = store_over(cx, state);
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let (view, window) = cx.add_window_view(|window, cx| Universe::new(handle.clone(), window, cx));
    window.simulate_resize(size(px(WIDTH), px(HEIGHT)));
    // The first frame measures the canvas and asks for the second, which plans with it.
    window.run_until_parked();
    Ui {
        store,
        view,
        window,
    }
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

impl Ui<'_> {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn bounds(&mut self, selector: &str) -> Option<Bounds<Pixels>> {
        self.window.debug_bounds(leak(selector.to_owned()))
    }

    fn must(&mut self, selector: &str) -> Bounds<Pixels> {
        self.bounds(selector)
            .unwrap_or_else(|| panic!("no element {selector}"))
    }

    /// Runs pending work; the test platform draws every dirty window (no frame by hand).
    fn settle(&mut self) {
        self.window.run_until_parked();
    }

    fn click(&mut self, selector: &str) {
        let c = self.must(selector).center();
        self.window.simulate_click(c, Modifiers::none());
        self.settle();
    }

    fn move_to(&mut self, at: gpui::Point<Pixels>) {
        self.window.simulate_mouse_move(at, None, Modifiers::none());
        self.settle();
    }

    fn wait(&mut self, ms: u64) {
        self.window
            .executor()
            .advance_clock(Duration::from_millis(ms));
        self.settle();
    }

    fn tooltip_commit(&mut self) -> Option<String> {
        self.view
            .read_with(self.window, |v, _| v.tooltip_commit().map(str::to_owned))
    }

    fn scroll_x(&mut self) -> Option<f64> {
        self.view.read_with(self.window, |v, _| v.scroll_x())
    }

    fn scroll_y(&mut self) -> f64 {
        self.view.read_with(self.window, |v, _| v.scroll_y())
    }

    fn wheel(&mut self, at: gpui::Point<Pixels>, dy: f32, modifiers: Modifiers) {
        self.window.simulate_event(ScrollWheelEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
            modifiers,
            touch_phase: TouchPhase::Moved,
        });
        self.settle();
    }

    /// An empty spot of the canvas: just under the axis band, left of the newest commits.
    fn canvas_spot(&mut self) -> gpui::Point<Pixels> {
        let b = self.must("graph-canvas");
        point(b.origin.x + px(300.0), b.origin.y + px(37.0))
    }
}

const ELECTRON: &str = "c24";

// ------------------------------------------------------------------ App.test.tsx (graph)

/// App.test.tsx `hovering a star shows a floating tooltip after a short pause`.
#[gpui::test]
fn hovering_a_star_shows_a_floating_tooltip_after_a_short_pause(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let star = ui.must(&format!("star-{ELECTRON}"));
    ui.move_to(star.center());
    assert_eq!(ui.st().hover_node.as_deref(), Some(ELECTRON));
    assert_eq!(ui.tooltip_commit(), None);
    assert!(ui.bounds("graph-tooltip").is_none());

    ui.wait(300);
    assert_eq!(ui.tooltip_commit().as_deref(), Some(ELECTRON));
    let tip = ui.must("graph-tooltip");
    let content = tip_content(&ui.st(), ELECTRON, 0).unwrap();
    let text = content.text();
    assert!(text.contains("Lena Fischer"), "{text}");
    assert!(text.contains("+1,900"), "{text}");
    // Floats in window coordinates beside the star, above every panel (TS: a fixed portal).
    let expected = tooltip_position(
        &TipAnchor {
            id: ELECTRON.to_owned(),
            left: f32::from(star.origin.x),
            right: f32::from(star.right()),
            top: f32::from(star.origin.y),
            bottom: f32::from(star.bottom()),
        },
        WIDTH,
        HEIGHT,
    );
    assert!((f32::from(tip.origin.x) - expected.left).abs() <= 1.0);
    assert!((f32::from(tip.origin.y) - expected.top).abs() <= 3.0);
    assert_eq!(f32::from(tip.size.width), expected.width);

    ui.move_to(point(px(5.0), px(HEIGHT - 5.0)));
    assert_eq!(ui.tooltip_commit(), None);
    assert!(ui.bounds("graph-tooltip").is_none());
    assert_eq!(ui.st().hover_node, None);
}

/// App.test.tsx `leaving before the pause shows no tooltip`.
#[gpui::test]
fn leaving_before_the_pause_shows_no_tooltip(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let star = ui.must(&format!("star-{ELECTRON}"));
    ui.move_to(star.center());
    ui.move_to(point(px(5.0), px(HEIGHT - 5.0)));
    ui.wait(300);
    assert_eq!(ui.tooltip_commit(), None);
    assert!(ui.bounds("graph-tooltip").is_none());
}

/// App.test.tsx `search counts matches`.
#[gpui::test]
fn search_counts_matches(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let input = ui
        .view
        .read_with(ui.window, |v, _| v.search_input().clone());
    ui.window
        .update(|window, cx| input.update(cx, |s, cx| s.focus(window, cx)));
    ui.settle();
    ui.window.simulate_input("oauth");
    ui.settle();
    assert_eq!(ui.st().search, "oauth");
    let count = ui
        .view
        .read_with(ui.window, |v, _| v.search_count().to_owned());
    assert_eq!(count, "4 found");
    assert_eq!(Search::new(&ui.st()).count_label(), "4 found");
    assert!(ui.bounds("search-count").is_some());
}

/// App.test.tsx `zoom buttons change the zoom level`.
#[gpui::test]
fn zoom_buttons_change_the_zoom_level(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.click("zoom-in");
    assert!((ui.st().zoom - 1.2).abs() < 1e-9);
    assert_eq!(zoom_label(ui.st().zoom), "120%");
    ui.click("zoom-reset");
    assert!((ui.st().zoom - 1.0).abs() < 1e-9);
    assert_eq!(zoom_label(ui.st().zoom), "100%");
    ui.click("zoom-out");
    assert_eq!(zoom_label(ui.st().zoom), "83%");
}

/// App.test.tsx `dropping a lane on another offers merge, rebase and PR`.
#[gpui::test]
fn dropping_a_lane_on_another_offers_merge_rebase_and_pr(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let from = ui.must("lane-row-3").center();
    let to = ui.must("lane-row-2").center();
    ui.window
        .simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for k in 1..=8_u8 {
        let t = f32::from(k) / 8.0;
        let at = point(from.x, from.y + (to.y - from.y) * t);
        ui.window
            .simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    }
    ui.window.run_until_parked();
    assert_eq!(ui.st().drag_over, Some(2));
    ui.window
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    ui.settle();
    let st = ui.st();
    let drop = st.drop.clone().expect("the drop menu opens");
    assert_eq!((drop.src, drop.dst), (3, 2));
    assert_eq!(st.drag_over, None);
    // The drop menu (gitaverse-ui-overlays) is named `src → dst`; its merge item clears the
    // menu and merges.
    assert_eq!(
        format!("{} → {}", st.lane_name(drop.src), st.lane_name(drop.dst)),
        "feature/graph-minimap → develop"
    );
    ui.store.update(|s| {
        s.drop = None;
        true
    });
    ui.store.merge(drop.src, drop.dst);
    ui.settle();
    assert!(
        ui.st()
            .toasts
            .iter()
            .any(|t| t.msg == "Merged feature/graph-minimap into develop")
    );
}

// ------------------------------------------------------------------ the graph's own behaviour

#[gpui::test]
fn clicking_a_star_selects_it_and_right_click_opens_the_commit_menu(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.click(&format!("star-{ELECTRON}"));
    assert_eq!(ui.st().sel, Selection::Commit(ELECTRON.to_owned()));

    let c = ui.must("star-c17").center();
    ui.move_to(c);
    assert_eq!(ui.st().hover_node.as_deref(), Some("c17"));
    ui.window
        .simulate_mouse_down(c, MouseButton::Right, Modifiers::none());
    ui.window
        .simulate_mouse_up(c, MouseButton::Right, Modifiers::none());
    ui.settle();
    let menu = ui.st().ctx.clone().unwrap();
    assert_eq!(menu.id.as_deref(), Some("c17"));
    assert_eq!(
        (menu.x, menu.y),
        (f64::from(f32::from(c.x)), f64::from(f32::from(c.y)))
    );
    assert_eq!(ui.st().hover_node, None);
}

/// Rows are low, so a small star's click area is what keeps it easy to hit: 24 px at least,
/// up to its corners, and never into the next row.
#[gpui::test]
fn a_star_takes_clicks_in_24_px_of_its_own_row_at_every_zoom(cx: &mut TestAppContext) {
    for zoom in [3.0, 1.0, 0.5] {
        let mut state = initial_state(false);
        state.zoom = zoom;
        let mut ui = open_with(cx, state);
        let commits = ui.st().commits.clone();
        let mut seen = 0;
        for c in &*commits {
            let Some(star) = ui.bounds(&format!("star-{}", c.id)) else {
                continue;
            };
            let row = ui.must(&format!("lane-row-{}", c.lane));
            // The chip under a merge takes its own clicks: see the test after this one.
            let least = if ui.bounds(&format!("fold-chip-{}", c.id)).is_some() {
                px(21.0)
            } else {
                px(24.0)
            };
            assert!(star.size.width >= px(24.0) && star.size.height >= least);
            assert!(
                star.top() >= row.top() && star.bottom() <= row.bottom(),
                "{} at {zoom}: {star:?} in {row:?}",
                c.id
            );
            seen += 1;
        }
        assert!(seen > 0);
        // A corner of the area is part of it.
        let star = ui.must(&format!("star-{ELECTRON}"));
        let corner = point(star.left() + px(1.0), star.top() + px(1.0));
        ui.window.simulate_click(corner, Modifiers::none());
        ui.settle();
        assert_eq!(ui.st().sel, Selection::Commit(ELECTRON.to_owned()));
    }
}

/// The chip and the star's area lie edge to edge: the pointer is on one of them, never on both.
#[gpui::test]
fn a_merges_chip_and_its_star_react_on_their_own(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.store.select("c11");
    ui.settle();
    let (star, chip) = (ui.must("star-c11"), ui.must("fold-chip-c11"));
    assert!(star.size.height >= px(24.0), "{star:?}");
    let above = point(star.center().x, chip.top() - px(1.0));
    let below = point(star.center().x, chip.top() + px(1.0));
    ui.move_to(above);
    assert_eq!(ui.st().hover_node.as_deref(), Some("c11"));
    ui.move_to(below);
    assert_eq!(ui.st().hover_node, None);
    ui.wait(300);
    assert_eq!(ui.tooltip_commit(), None, "the chip has its own tooltip");

    ui.store.update(|s| {
        s.right_open = false;
        true
    });
    ui.store.select("c12");
    ui.settle();
    let (x, edge) = (
        ui.must("star-c11").center().x,
        ui.must("fold-chip-c11").top(),
    );
    ui.window
        .simulate_click(point(x, edge - px(1.0)), Modifiers::none());
    ui.settle();
    assert_eq!(ui.st().sel, Selection::Commit("c11".to_owned()));
    assert!(!ui.st().right_open, "the star only selects");
    // Selecting it moved the graph.
    let (x, edge) = (
        ui.must("star-c11").center().x,
        ui.must("fold-chip-c11").top(),
    );
    ui.window
        .simulate_click(point(x, edge + px(1.0)), Modifiers::none());
    ui.settle();
    assert!(ui.st().right_open, "the chip lists the folded commits");
}

/// A graph that gets lower keeps the selected row in view, unless it was scrolled away.
#[gpui::test]
fn a_lower_graph_keeps_the_selected_row_in_view(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let last = ui.st().visible_lanes().len() - 1;
    let id = head_of(&ui.st().commits, ui.st().visible_lanes()[last])
        .unwrap()
        .id
        .clone();
    ui.store.select(&id);
    ui.settle();
    let row = format!("lane-row-{last}");
    let resize = |ui: &mut Ui<'_>, height: f32| {
        ui.window.simulate_resize(size(px(WIDTH), px(height)));
        ui.settle();
    };
    for height in [300.0, SHORT_HEIGHT] {
        resize(&mut ui, height);
        let (row, area) = (ui.must(&row), ui.must("graph-area"));
        assert!(
            row.top() >= area.top() && row.bottom() <= area.bottom(),
            "{height}: {row:?} in {area:?}"
        );
    }
    // Scrolled to the first rows, the selected one stays out of view.
    resize(&mut ui, 260.0);
    let spot = ui.canvas_spot();
    ui.wheel(spot, 2_000.0, Modifiers::none());
    assert_eq!(ui.scroll_y(), 0.0);
    resize(&mut ui, SHORT_HEIGHT);
    assert_eq!(ui.scroll_y(), 0.0);
}

#[gpui::test]
fn shift_f10_opens_the_menu_of_the_selected_commit(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.click(&format!("star-{ELECTRON}"));
    let focus = ui.view.read_with(ui.window, gpui::Focusable::focus_handle);
    ui.window.update(|window, cx| window.focus(&focus, cx));
    ui.settle();
    ui.window.simulate_keystrokes("shift-f10");
    ui.settle();
    assert_eq!(
        ui.st().ctx.clone().and_then(|m| m.id).as_deref(),
        Some(ELECTRON)
    );
}

#[gpui::test]
fn lanes_select_their_head_highlight_on_hover_and_open_the_branch_menu(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let row = ui.must("lane-row-2");
    ui.move_to(row.center());
    assert_eq!(ui.st().hover_lane, Some(2));
    ui.click("lane-row-2");
    let head = head_of(&ui.st().commits, 2).unwrap().id.clone();
    assert_eq!(ui.st().sel, Selection::Commit(head));
    ui.window
        .simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::none());
    ui.settle();
    assert_eq!(ui.st().ctx.clone().and_then(|m| m.lane), Some(2));
    ui.move_to(point(px(WIDTH - 5.0), px(HEIGHT - 5.0)));
    assert_eq!(ui.st().hover_lane, None);
}

#[gpui::test]
fn double_clicking_a_lane_checks_it_out(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let before = ui.st().head;
    let target = usize::from(before != 1);
    let c = ui.must(&format!("lane-row-{target}")).center();
    ui.window.simulate_event(gpui::MouseDownEvent {
        position: c,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    ui.window.simulate_event(gpui::MouseUpEvent {
        position: c,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 2,
    });
    ui.settle();
    let st = ui.st();
    // The demo has local changes, so checkout either switches or asks how to carry them.
    assert!(st.head == target || st.co_target == Some(target) || st.modal.is_some());
}

/// Rust addition: the drag pans the lanes too, like a map (still no selection).
#[gpui::test]
fn dragging_the_canvas_pans_through_time_and_lanes(cx: &mut TestAppContext) {
    let mut ui = open_short(cx);
    let centre = ui.must("graph-canvas").center();
    ui.wheel(centre, 600.0, Modifiers::shift());
    let start = ui.scroll_x().unwrap();
    assert_eq!(ui.scroll_y(), 0.0);
    let from = ui.canvas_spot();
    let sel = ui.st().sel.clone();
    ui.window
        .simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    ui.window.simulate_mouse_move(
        point(from.x + px(100.0), from.y - px(60.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    ui.window.simulate_mouse_up(
        point(from.x + px(100.0), from.y - px(60.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    ui.settle();
    assert!((ui.scroll_x().unwrap() - (start - 100.0)).abs() < 0.5);
    assert!((ui.scroll_y() - 60.0).abs() < 0.5, "{}", ui.scroll_y());
    assert_eq!(ui.st().sel, sel);
}

/// Rust addition: while the lanes do not all fit, the wheel over the graph scrolls them (the
/// branch bar follows) and Shift+wheel moves through time.
#[gpui::test]
fn the_wheel_over_the_graph_scrolls_the_lanes_when_they_do_not_fit(cx: &mut TestAppContext) {
    let mut ui = open_short(cx);
    let centre = ui.must("graph-canvas").center();
    let row_before = ui.must("lane-row-1").origin.y;
    let x_before = ui.scroll_x();
    ui.wheel(centre, -50.0, Modifiers::none());
    assert!((ui.scroll_y() - 50.0).abs() < 0.5, "{}", ui.scroll_y());
    assert_eq!(ui.scroll_x(), x_before, "time stays put");
    let row_after = ui.must("lane-row-1").origin.y;
    assert!((f32::from(row_before - row_after) - 50.0).abs() < 0.5);
    // Back up; never above the top.
    ui.wheel(centre, 500.0, Modifiers::none());
    assert_eq!(ui.scroll_y(), 0.0);
    // Shift+wheel: through time, the lanes stay put.
    ui.wheel(centre, 200.0, Modifiers::shift());
    assert_eq!(ui.scroll_y(), 0.0);
    assert!(ui.scroll_x().is_some());
}

/// Rust addition: the vertical scrollbar's thumb drags the lanes.
#[gpui::test]
fn the_vertical_scrollbar_drags_the_lanes(cx: &mut TestAppContext) {
    let mut ui = open_short(cx);
    let thumb = ui.must("lane-scrollbar");
    let sel = ui.st().sel.clone();
    let from = thumb.center();
    ui.window
        .simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    ui.window.simulate_mouse_move(
        point(from.x, from.y + px(30.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    ui.window.simulate_mouse_up(
        point(from.x, from.y + px(30.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    ui.settle();
    // One pixel of the track is more than one pixel of the lanes.
    assert!(ui.scroll_y() > 30.0, "{}", ui.scroll_y());
    // The drag did not pan through time nor select.
    assert_eq!(ui.scroll_x(), None);
    assert_eq!(ui.st().sel, sel);
}

/// Rust addition: selecting a commit on a lane already on screen leaves the rows still; one off
/// screen is centred.
#[gpui::test]
fn selecting_a_commit_on_a_visible_lane_keeps_the_rows_still(cx: &mut TestAppContext) {
    let mut ui = open_short(cx);
    let main = gitaverse_ui_model::demo::lane::MAIN;
    let tip = head_of(&ui.st().commits, main).unwrap().id.clone();
    ui.store.select(&tip);
    ui.settle();
    assert_eq!(ui.scroll_y(), 0.0);
}

#[gpui::test]
fn selecting_a_commit_off_screen_centres_its_lane(cx: &mut TestAppContext) {
    let mut ui = open_short(cx);
    let crlf = gitaverse_ui_model::demo::lane::CRLF;
    let tip = head_of(&ui.st().commits, crlf).unwrap().id.clone();
    ui.store.select(&tip);
    ui.settle();
    assert!(ui.scroll_y() > 0.0);
    let row = ui.must(&format!("lane-row-{crlf}"));
    let canvas = ui.must("graph-canvas");
    assert!(row.center().y > canvas.origin.y && row.center().y < canvas.bottom());
    // The next lane up is on screen too: a commit on it leaves the rows where they are.
    let y = ui.scroll_y();
    let above = head_of(&ui.st().commits, crlf - 1).unwrap().id.clone();
    ui.store.select(&above);
    ui.settle();
    assert_eq!(ui.scroll_y(), y);
}

/// Rust addition: the selected lane keeps its row marked and a band across the graph.
#[gpui::test]
fn the_selected_lane_is_marked_in_the_bar_and_the_graph(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.click("lane-row-3");
    let st = ui.st();
    assert_eq!(gitaverse_ui_model::graph::selected_lane(&st), Some(3));
    let band = gitaverse_ui_graph::plan::plan_frame(
        gitaverse_ui_graph::plan::PlanInput {
            s: &st,
            index: &GraphIndex::with_folds(&st.commits, &st.folds),
            related: None,
            theme: &gitaverse_ui_theme::Theme::DARK,
            now_ms: 0,
        },
        gitaverse_ui_graph::plan::Viewport {
            x: 0.0,
            y: 0.0,
            width: 2000.0,
            height: 2000.0,
        },
    )
    .lane_band
    .map(|b| b.lane);
    assert_eq!(band, Some(3));
    assert!(ui.bounds("lane-col").is_some());
    // Selecting a commit elsewhere moves the mark with it.
    ui.store.select("c0");
    ui.settle();
    let lane = ui.st().commit("c0").map(|c| c.lane);
    assert_eq!(gitaverse_ui_model::graph::selected_lane(&ui.st()), lane);
}

/// Rust addition: a click on a hidden lane's row is impossible, but Go to branch reaches it:
/// the row comes back and its newest commit is selected and scrolled to.
#[gpui::test]
fn going_to_a_hidden_lane_shows_its_row_again(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.store.update(|s| {
        s.focus_head = true;
        true
    });
    ui.settle();
    let minimap = gitaverse_ui_model::demo::lane::MINIMAP;
    assert!(ui.bounds(&format!("lane-row-{minimap}")).is_none());
    ui.store.go_to_lane(minimap);
    ui.settle();
    assert!(!ui.st().focus_head);
    assert!(ui.bounds(&format!("lane-row-{minimap}")).is_some());
}

#[gpui::test]
fn the_wheel_scrolls_through_time_and_ctrl_wheel_zooms_on_the_pointer(cx: &mut TestAppContext) {
    // Focus HEAD: the two lanes shown fit, so the plain wheel moves through time.
    let mut state = initial_state(false);
    state.focus_head = true;
    let mut ui = open_with(cx, state);
    // Starts scrolled to the newest commits.
    assert_eq!(ui.scroll_x(), None);
    let canvas = ui.must("graph-canvas");
    ui.wheel(canvas.center(), 200.0, Modifiers::none());
    assert_eq!(ui.scroll_y(), 0.0);
    let after = ui.scroll_x().unwrap();
    let st = ui.st();
    let m = GraphMetrics::new(&st, &GraphIndex::new(&st.commits));
    let max = m.max_scroll_x(f64::from(f32::from(canvas.size.width)));
    assert!((after - (max - 200.0)).abs() < 0.5, "{after} vs {max}");

    // The column under the pointer stays put while zooming.
    let pointer = point(canvas.origin.x + px(400.0), canvas.center().y);
    let col_before = (after + 400.0 - m.g.pad_left) / (96.0 * st.zoom);
    ui.wheel(pointer, 120.0, Modifiers::control());
    let z = ui.st().zoom;
    assert!((z - 1.1).abs() < 1e-9);
    let scrolled = ui.scroll_x().unwrap();
    let col_after = (scrolled + 400.0 - m.g.pad_left) / (96.0 * z);
    assert!((col_after - col_before).abs() < 0.01);
    ui.wheel(pointer, -120.0, Modifiers::control());
    assert!((ui.st().zoom - 1.0).abs() < 1e-9);
}

#[gpui::test]
fn header_toggles_focus_head_star_size_and_loads_older_commits(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.click("chip-focus-head");
    assert!(ui.st().focus_head);
    ui.click("chip-focus-head");
    assert!(!ui.st().focus_head);
    ui.click("seg-size-files");
    assert_eq!(ui.st().size_by, gitaverse_ui_model::SizeBy::Files);
    ui.click("seg-size-uniform");
    assert_eq!(ui.st().size_by, gitaverse_ui_model::SizeBy::Uniform);
    let loaded = ui.st().loaded;
    ui.click("button-load-older-head");
    ui.wait(2000);
    assert!(ui.st().loaded > loaded || ui.st().op.is_some() || !ui.st().toasts.is_empty());
}

#[gpui::test]
fn the_working_changes_node_and_stash_markers_act_on_click(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.click(&format!("star-{ELECTRON}"));
    ui.click("wip-node");
    assert_eq!(ui.st().sel, Selection::Wip);
    ui.click("stash-0");
    let st = ui.st();
    let toast = st
        .toasts
        .iter()
        .find(|t| t.msg == format!("stash@{{0}}: {}", st.stashes[0].msg))
        .expect("a toast for the stash");
    assert_eq!(toast.actions.len(), 1);
    assert_eq!(toast.actions[0].label, "Apply");
    let stashes = st.stashes.len();
    toast.actions[0].run.run();
    ui.settle();
    assert_eq!(ui.st().stashes.len(), stashes - 1);
}

#[gpui::test]
fn the_pr_pill_opens_the_pull_request_panel(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.store.update(|s| {
        s.right_open = false;
        true
    });
    ui.settle();
    ui.click("pr-42");
    assert_eq!(ui.st().rp, RightPanelMode::PullRequest);
    assert!(ui.st().right_open);
}

#[gpui::test]
fn the_conflict_pill_starts_the_rebase(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let lane = ui
        .st()
        .lanes
        .iter()
        .position(|l| l.conflict.is_some())
        .unwrap();
    ui.click(&format!("conflict-{lane}"));
    ui.wait(3000);
    assert!(ui.st().rebase.is_some() || ui.st().op.is_some());
}

#[gpui::test]
fn the_store_scrolls_the_graph_and_focuses_the_search(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let first = ui
        .st()
        .commits
        .iter()
        .min_by_key(|c| c.col)
        .unwrap()
        .clone();
    ui.store.select(&first.id);
    ui.settle();
    // Scrolled so the oldest commit is centred (clamped at the start of the canvas).
    assert_eq!(ui.scroll_x(), Some(0.0));
    assert!(ui.bounds(&format!("star-{}", first.id)).is_some());

    handle_key(&ui.store, &KeyInput::new("f").ctrl());
    ui.settle();
    let input = ui
        .view
        .read_with(ui.window, |v, _| v.search_input().clone());
    let focused = ui
        .window
        .update(|window, cx| gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window));
    assert!(focused);
}

#[gpui::test]
fn only_the_visible_part_of_a_hundred_thousand_commits_is_built(cx: &mut TestAppContext) {
    let mut state = initial_state(false);
    state.commits = (0..100_000_u32)
        .map(|i| Commit {
            id: format!("s{i}"),
            lane: (i % 6) as usize,
            parents: if i >= 6 {
                vec![format!("s{}", i - 6)]
            } else {
                Vec::new()
            },
            msg: format!("Commit {i}"),
            author: "ana".to_owned(),
            col: i,
            ts: 1_700_000_000_000 + i64::from(i) * 3_600_000,
            ..Commit::default()
        })
        .collect();
    state.stashes.clear();
    state.sel = Selection::Wip;
    let mut ui = open_with(cx, state);
    // The newest commits are on screen, the oldest are not built at all.
    assert!(ui.bounds("star-s99999").is_some());
    assert!(ui.bounds("star-s0").is_none());
    // Hovering re-renders without walking the history.
    let star = ui.must("star-s99990");
    let started = Instant::now();
    ui.move_to(star.center());
    assert_eq!(ui.st().hover_node.as_deref(), Some("s99990"));
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// rust-coding-standards.md §15.5 and ADR-0004 decision 9: only the visible commits have an
/// accessible item, so moving through the history with the keyboard scrolls the graph and the
/// selected commit (the list's active descendant) is always built, even hundreds of columns
/// away from where the walk started.
#[gpui::test]
fn walking_a_hundred_thousand_commits_with_the_keyboard_keeps_the_selection_built(
    cx: &mut TestAppContext,
) {
    let mut state = initial_state(false);
    state.commits = (0..100_000_u32)
        .map(|i| Commit {
            id: format!("s{i}"),
            lane: (i % 6) as usize,
            parents: if i >= 6 {
                vec![format!("s{}", i - 6)]
            } else {
                Vec::new()
            },
            msg: format!("Commit {i}"),
            author: "ana".to_owned(),
            col: i,
            ts: 1_700_000_000_000 + i64::from(i) * 3_600_000,
            ..Commit::default()
        })
        .collect();
    state.stashes.clear();
    state.sel = Selection::Wip;
    let mut ui = open_with(cx, state);
    ui.store.select("s99999");
    ui.settle();
    for step in 1..=60_u32 {
        handle_key(&ui.store, &KeyInput::new("ArrowDown").shift());
        ui.settle();
        let id = format!("s{}", 99_999 - 6 * step);
        assert_eq!(ui.st().sel, Selection::Commit(id.clone()), "step {step}");
        assert!(
            ui.bounds(&format!("star-{id}")).is_some(),
            "step {step}: {id} is built"
        );
    }
    // 360 columns to the left: the first viewport's stars are gone.
    assert!(ui.bounds("star-s99999").is_none());

    handle_key(&ui.store, &KeyInput::new("ArrowLeft"));
    ui.settle();
    let Selection::Commit(id) = ui.st().sel.clone() else {
        panic!("a commit stays selected");
    };
    assert_ne!(id, "s99639");
    assert!(ui.bounds(&format!("star-{id}")).is_some());
}

/// Debug selectors of the stars the last frame built.
fn drawn_stars(ui: &mut Ui<'_>) -> Vec<String> {
    let ids: Vec<String> = ui.st().commits.iter().map(|c| c.id.clone()).collect();
    ids.into_iter()
        .filter(|id| ui.bounds(&format!("star-{id}")).is_some())
        .collect()
}

/// The frame after a resize plans with the measured canvas on its own: no event and no manual
/// redraw is needed for the stars, pills and labels of the new viewport to appear (the audit's
/// "first click in the graph does not select" bug: GPUI ignores `Window::refresh` while
/// drawing, so the view asks for the next frame itself).
#[gpui::test]
fn a_resized_canvas_draws_its_stars_without_another_event(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        set_theme(cx, ThemeKind::Dark);
    });
    let store = store_over(cx, initial_state(false));
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let (view, window) = cx.add_window_view(|window, cx| Universe::new(handle.clone(), window, cx));
    let mut ui = Ui {
        store,
        view,
        window,
    };
    for (w, h) in [(WIDTH, HEIGHT), (900.0, 700.0), (1280.0, 800.0)] {
        ui.window.simulate_resize(size(px(w), px(h)));
        // Only the test platform's own frames: no `draw` or `refresh` by hand.
        ui.window.run_until_parked();
        let auto = drawn_stars(&mut ui);
        assert!(
            auto.iter().any(|id| id == ELECTRON),
            "{w}x{h}: c24 is drawn"
        );
        // A frame forced by hand changes nothing: the automatic one was already current.
        ui.window.update(|window, cx| window.draw(cx).clear(cx));
        ui.window.run_until_parked();
        assert_eq!(drawn_stars(&mut ui), auto, "{w}x{h}");
    }
    // The first click on a star selects it.
    let star = ui.must(&format!("star-{ELECTRON}"));
    ui.window.simulate_click(star.center(), Modifiers::none());
    ui.window.run_until_parked();
    assert_eq!(ui.st().sel, Selection::Commit(ELECTRON.to_owned()));
}

/// The demo's c11 merged `feature/word-diff`: its commits are folded into it, and its chip
/// opens them in the details panel.
#[gpui::test]
fn a_merge_chip_selects_the_merge_and_opens_its_folded_commits(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    // Scroll c11 into view, then select something else.
    ui.store.select("c11");
    ui.settle();
    ui.store.select("c12");
    ui.store.update(|s| {
        s.right_open = false;
        true
    });
    ui.settle();
    assert!(
        ui.bounds("star-w2").is_none(),
        "folded commits have no star"
    );
    ui.click("fold-chip-c11");
    assert_eq!(ui.st().sel, Selection::Commit("c11".to_owned()));
    assert!(ui.st().right_open);
    // A folded commit selected is shown on its merge: the chip stays, the star is selected.
    ui.store.select("w2");
    ui.settle();
    assert!(ui.bounds("fold-chip-c11").is_some());
    assert_eq!(ui.st().sel, Selection::Commit("w2".to_owned()));
}
