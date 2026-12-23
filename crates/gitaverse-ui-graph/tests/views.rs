//! The Universe on GPUI's headless test platform (`TestAppContext`, rust-coding-standards.md
//! §15.6): the `App.test.tsx` cases this crate owns (`PARITY.md`), driven like a user over the
//! demo repository, plus the graph's own interactions (picking, menus, dragging pills, panning,
//! wheel and zoom, the store's view hooks, narrow panes and a 100,000-commit history).
//!
//! The test platform has no text system (text has no width) and no accessibility tree
//! (`gitaverse-ui-theme`'s canary), so these tests check state, geometry and which elements
//! exist. What needs the width of a text is tested in `names` and `plan`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use gitaverse_testing::FakeClock;
use gitaverse_ui_graph::plan::Search;
use gitaverse_ui_graph::tooltip::{TipAnchor, TipOf, tip_content, tooltip_position};
use gitaverse_ui_graph::{Universe, zoom_label};
use gitaverse_ui_model::demo::{DEMO_NOW, lane};
use gitaverse_ui_model::graph::head_of;
use gitaverse_ui_model::history::geometry::Scroll;
use gitaverse_ui_model::test_support::{FakeBridge, oid, snapshot};
use gitaverse_ui_model::{
    AppState, AppStore, BranchRef, Commit, GitBridge, KeyInput, Lane, LaneKind, RepoOp,
    RightPanelMode, Selection, StoreDeps, ThemeKind, Worktree, handle_key, initial_state,
};
use gitaverse_ui_theme::{StoreHandle, set_theme};
use gpui::{
    AppContext as _, Bounds, Entity, Modifiers, MouseButton, Pixels, ScrollDelta, ScrollWheelEvent,
    TestAppContext, TouchPhase, VisualTestContext, point, px, size,
};

const WIDTH: f32 = 1440.0;
/// The whole demo fits.
const HEIGHT: f32 = 1600.0;
/// Ten rows or so: the demo scrolls.
const SHORT_HEIGHT: f32 = 360.0;
/// A row at 100 %.
const ROW: f64 = 28.0;

struct Ui<'a> {
    store: Arc<AppStore>,
    view: Entity<Universe>,
    window: &'a mut VisualTestContext,
}

fn store_over(
    cx: &TestAppContext,
    state: AppState,
    bridge: Option<Arc<FakeBridge>>,
) -> Arc<AppStore> {
    let executor = cx.executor();
    AppStore::with_state(
        state,
        StoreDeps {
            clock: Arc::new(FakeClock::starting_at(
                Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
                Duration::ZERO,
            )),
            bridge: bridge.map(|b| b as Arc<dyn GitBridge>),
            spawn: Arc::new(move |future| executor.spawn(future).detach()),
        },
    )
}

/// The demo window (TS `renderApp`): a desktop-sized window showing the Universe.
fn open(cx: &mut TestAppContext) -> Ui<'_> {
    open_with(cx, initial_state(false))
}

/// The demo window made low, so that the rows scroll. It stands at the top.
fn open_short(cx: &mut TestAppContext) -> Ui<'_> {
    let mut ui = open(cx);
    ui.resize(WIDTH, SHORT_HEIGHT);
    assert_eq!(ui.scroll(), Scroll::default());
    ui
}

fn open_with(cx: &mut TestAppContext, state: AppState) -> Ui<'_> {
    open_over(cx, state, None)
}

fn open_over(cx: &mut TestAppContext, state: AppState, bridge: Option<Arc<FakeBridge>>) -> Ui<'_> {
    cx.update(|cx| {
        gpui_component::init(cx);
        set_theme(cx, ThemeKind::Dark);
    });
    let store = store_over(cx, state, bridge);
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

    fn scroll(&mut self) -> Scroll {
        self.view.read_with(self.window, |v, _| v.scroll())
    }

    fn line_name(&mut self) -> Option<String> {
        self.view
            .read_with(self.window, |v, _| v.tooltip_line().map(str::to_owned))
    }

    fn resize(&mut self, width: f32, height: f32) {
        self.window.simulate_resize(size(px(width), px(height)));
        self.settle();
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

    fn press(&mut self, at: gpui::Point<Pixels>, button: MouseButton, click_count: usize) {
        self.window.simulate_event(gpui::MouseDownEvent {
            position: at,
            modifiers: Modifiers::none(),
            button,
            click_count,
            first_mouse: false,
        });
    }

    fn release(&mut self, at: gpui::Point<Pixels>, button: MouseButton, click_count: usize) {
        self.window.simulate_event(gpui::MouseUpEvent {
            position: at,
            modifiers: Modifiers::none(),
            button,
            click_count,
        });
        self.settle();
    }

    fn right_click(&mut self, at: gpui::Point<Pixels>) {
        self.press(at, MouseButton::Right, 1);
        self.release(at, MouseButton::Right, 1);
    }

    fn double_click(&mut self, at: gpui::Point<Pixels>) {
        for count in 1..=2 {
            self.press(at, MouseButton::Left, count);
            self.release(at, MouseButton::Left, count);
        }
    }

    /// Presses at `from` and moves to `to` in small steps, without letting go.
    fn drag(&mut self, from: gpui::Point<Pixels>, to: gpui::Point<Pixels>) {
        self.press(from, MouseButton::Left, 1);
        for k in 1..=8_u8 {
            let t = f32::from(k) / 8.0;
            let at = from + (to - from) * t;
            self.window
                .simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        }
        self.window.run_until_parked();
    }

    /// The pill of a lane.
    fn pill(&mut self, lane: usize) -> Bounds<Pixels> {
        let name = self.st().lanes[lane].name.clone();
        self.must(&format!("branch-{name}"))
    }

    /// Whether all of an element is in the rows' area.
    fn in_view(&mut self, selector: &str) -> bool {
        let area = self.must("graph-canvas");
        self.bounds(selector)
            .is_some_and(|b| b.top() >= area.top() && b.bottom() <= area.bottom())
    }

    /// Of a row, how far below the top of the rows' area it stands.
    fn row_top(&mut self, id: &str) -> f32 {
        let area = self.must("graph-canvas");
        f32::from(self.must(&format!("row-{id}")).top() - area.top())
    }
}

/// A commit some rows below the newest one.
const ELECTRON: &str = "c24";

/// `n` commits over six lanes, one per hour.
fn long_history(n: u32) -> AppState {
    let mut state = initial_state(false);
    state.commits = (0..n)
        .map(|i| Commit {
            id: format!("s{i}"),
            lane: (i % 6) as usize,
            parents: i
                .checked_sub(6)
                .map(|p| format!("s{p}"))
                .into_iter()
                .collect(),
            msg: format!("Commit {i}"),
            author: "ana".to_owned(),
            seq: i,
            ts: 1_700_000_000_000 + i64::from(i) * 3_600_000,
            ..Commit::default()
        })
        .collect();
    state.stashes.clear();
    state.sel = Selection::Wip;
    state
}

/// As many branches as lanes, each with one commit of its own.
fn many_lanes(lanes: u32) -> AppState {
    let mut state = long_history(0);
    state.commits = (0..lanes * 4)
        .map(|i| Commit {
            id: format!("s{i}"),
            lane: (i % lanes) as usize,
            parents: i
                .checked_sub(lanes)
                .map(|p| format!("s{p}"))
                .into_iter()
                .collect(),
            msg: format!("Commit {i}"),
            seq: i,
            ts: 1_700_000_000_000 + i64::from(i) * 3_600_000,
            ..Commit::default()
        })
        .collect();
    state.lanes = (0..lanes)
        .map(|k| Lane {
            name: format!("topic/{k}"),
            color: "#56B4E9".to_owned(),
            kind: Some(LaneKind::Local),
            ..Lane::default()
        })
        .collect::<Vec<_>>()
        .into();
    state.refs.clear();
    state.folds = Vec::new().into();
    state.hidden.clear();
    state.head = 0;
    state
}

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
            of: TipOf::Commit(ELECTRON.to_owned()),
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

/// Enter goes on to the next commit found, Shift+Enter back, and the search keeps the focus.
#[gpui::test]
fn enter_in_the_search_goes_to_the_commits_it_finds(cx: &mut TestAppContext) {
    let mut ui = open_short(cx);
    let input = ui
        .view
        .read_with(ui.window, |v, _| v.search_input().clone());
    ui.window
        .update(|window, cx| input.update(cx, |s, cx| s.focus(window, cx)));
    ui.settle();
    ui.window.simulate_input("oauth");
    let mut press = |keys: &str| {
        ui.window.simulate_keystrokes(keys);
        ui.settle();
        let s = ui.st();
        let Selection::Commit(id) = &s.sel else {
            panic!("no commit is selected after {keys}");
        };
        assert!(s.commit(id).unwrap().msg.to_lowercase().contains("oauth"));
        assert!(ui.in_view(&format!("row-{id}")), "{id} after {keys}");
        id.clone()
    };
    let first = press("enter");
    let second = press("enter");
    assert_ne!(first, second);
    assert_eq!(press("shift-enter"), first);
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

/// App.test.tsx `dropping a lane on another offers merge, rebase and PR`: the pills of the two
/// branches are dragged now.
#[gpui::test]
fn dropping_a_branch_on_another_offers_merge_rebase_and_pr(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let from = ui.pill(lane::MINIMAP).center();
    let to = ui.pill(lane::DEVELOP).center();
    let (scroll, sel) = (ui.scroll(), ui.st().sel.clone());
    ui.drag(from, to);
    assert_eq!(ui.st().drag_over, Some(lane::DEVELOP));
    ui.release(to, MouseButton::Left, 1);
    let st = ui.st();
    let drop = st.drop.clone().expect("the drop menu opens");
    assert_eq!((drop.src, drop.dst), (lane::MINIMAP, lane::DEVELOP));
    assert_eq!(st.drag_over, None);
    assert_eq!((ui.scroll(), &st.sel), (scroll, &sel), "no pan, no pick");
    // The drop menu (gitaverse-ui-overlays) is named `src → dst`; its merge item clears the
    // menu and merges.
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

// ------------------------------------------------------------------ rows

/// One row per commit, from the newest down, with the working changes first and no gaps.
#[gpui::test]
fn the_rows_go_from_the_newest_commit_down(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let mut commits = ui.st().commits.to_vec();
    commits.sort_by_key(|c| std::cmp::Reverse(c.seq));
    let area = ui.must("graph-canvas");
    assert_eq!(ui.must("row-wip").top(), area.top());
    let mut above = ui.must("row-wip").bottom();
    for c in commits {
        let row = ui.must(&format!("row-{}", c.id));
        let gap = f32::from(row.top() - above);
        // A stash has its own row above the commit it was made on.
        let stashes = ui.st().stashes.iter().filter(|s| s.base == c.id).count();
        #[expect(clippy::cast_precision_loss, reason = "a few rows")]
        let expected = stashes as f32 * 28.0;
        assert!((gap - expected).abs() < 0.01, "{}: {gap}", c.id);
        assert!((f32::from(row.size.height) - 28.0).abs() < 0.01);
        assert_eq!((row.left(), row.right()), (area.left(), area.right()));
        let star = ui.must(&format!("star-{}", c.id));
        assert!((f32::from(star.center().y - row.center().y)).abs() < 0.01);
        above = row.bottom();
    }
}

/// The whole row takes the click, not only the star.
#[gpui::test]
fn a_click_anywhere_in_a_row_picks_it_and_right_click_opens_the_commit_menu(
    cx: &mut TestAppContext,
) {
    let mut ui = open(cx);
    let row = ui.must(&format!("row-{ELECTRON}"));
    for x in [row.left() + px(4.0), row.center().x, row.right() - px(20.0)] {
        ui.store.select_wip();
        ui.settle();
        ui.window
            .simulate_click(point(x, row.top() + px(3.0)), Modifiers::none());
        ui.settle();
        assert_eq!(ui.st().sel, Selection::Commit(ELECTRON.to_owned()), "{x:?}");
    }
    ui.store.select_wip();
    ui.settle();
    ui.click(&format!("star-{ELECTRON}"));
    assert_eq!(ui.st().sel, Selection::Commit(ELECTRON.to_owned()));

    let star = ui.must("star-c17").center();
    ui.move_to(star);
    assert_eq!(ui.st().hover_node.as_deref(), Some("c17"));
    let text = point(ui.must("row-c17").left() + px(200.0), star.y);
    for at in [star, text] {
        ui.right_click(at);
        let menu = ui.st().ctx.clone().unwrap();
        assert_eq!(menu.id.as_deref(), Some("c17"));
        assert_eq!(
            (menu.x, menu.y),
            (f64::from(f32::from(at.x)), f64::from(f32::from(at.y)))
        );
        assert_eq!(ui.st().hover_node, None);
    }
}

/// Reading a summary must not make the rest of the history fade.
#[gpui::test]
fn only_the_star_lights_the_lineage(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let row = ui.must(&format!("row-{ELECTRON}"));
    ui.move_to(point(row.left() + px(200.0), row.center().y));
    ui.wait(300);
    assert_eq!(ui.st().hover_node, None);
    assert_eq!(ui.tooltip_commit(), None);
}

/// However small a star is drawn, it is easy to point at, and it stays in its row.
#[gpui::test]
fn a_star_can_be_pointed_at_in_its_own_row_at_every_zoom(cx: &mut TestAppContext) {
    for zoom in [3.0, 1.0, 0.5] {
        let mut state = initial_state(false);
        state.zoom = zoom;
        let mut ui = open_with(cx, state);
        for c in &*ui.st().commits.clone() {
            let Some(star) = ui.bounds(&format!("star-{}", c.id)) else {
                continue;
            };
            let row = ui.must(&format!("row-{}", c.id));
            assert!(star.size.width >= px(16.0));
            assert!(
                star.top() >= row.top() && star.bottom() <= row.bottom(),
                "{} at {zoom}: {star:?} in {row:?}",
                c.id
            );
        }
    }
}

/// A star that leaves the view under a resting pointer takes its light with it.
#[gpui::test]
fn the_lineage_is_not_lit_by_a_star_that_is_gone(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, long_history(300));
    ui.resize(WIDTH, 700.0);
    let star = ui.must("star-s296").center();
    let far = |ui: &mut Ui<'_>| ui.wheel(star, -300.0, Modifiers::none());
    let key = |ui: &mut Ui<'_>| {
        handle_key(&ui.store, &KeyInput::new("End").ctrl());
        ui.settle();
    };
    let moves: [&dyn Fn(&mut Ui<'_>); 2] = [&far, &key];
    for away in moves {
        ui.wheel(star, 100_000.0, Modifiers::none());
        ui.move_to(point(px(5.0), px(5.0)));
        ui.move_to(star);
        ui.wait(300);
        assert_eq!(ui.st().hover_node.as_deref(), Some("s296"));
        assert_eq!(ui.tooltip_commit().as_deref(), Some("s296"));
        away(&mut ui);
        assert_eq!(ui.st().hover_node, None);
        assert_eq!(ui.tooltip_commit(), None);
    }
}

/// Pointing at a line between two stars says whose line it is.
#[gpui::test]
fn a_line_between_two_stars_names_its_branch(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let (star, row) = (ui.must("star-c12"), ui.must("row-c13"));
    let main = ui.st().commit("c12").unwrap().lane;
    assert_ne!(ui.st().commit("c13").unwrap().lane, main);
    ui.move_to(point(star.center().x, row.center().y));
    assert_eq!(ui.line_name(), None, "not before the pause");
    ui.wait(300);
    let name = ui.line_name().expect("a name");
    assert!(
        name.starts_with(&ui.st().lane_name(main).to_owned()),
        "{name}"
    );
    assert!(ui.bounds("line-tooltip").is_some());
    assert_eq!(ui.st().hover_node, None);
    // Beside the line there is nothing to say.
    ui.move_to(point(row.left() + px(200.0), row.center().y));
    assert_eq!(ui.line_name(), None);
    assert!(ui.bounds("line-tooltip").is_none());
}

/// A graph that gets lower keeps the picked row in view, unless it was scrolled away.
#[gpui::test]
fn a_lower_graph_keeps_the_picked_row_in_view(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.store.select("c2");
    ui.settle();
    for height in [500.0, SHORT_HEIGHT] {
        ui.resize(WIDTH, height);
        assert!(ui.in_view("row-c2"), "{height}");
    }
    // Scrolled to the newest rows, the picked one stays out of view.
    let at = ui.must("graph-canvas").center();
    ui.wheel(at, 4_000.0, Modifiers::none());
    assert_eq!(ui.scroll().rows, 0.0);
    ui.resize(WIDTH, 300.0);
    assert_eq!(ui.scroll().rows, 0.0);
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

// ------------------------------------------------------------------ pills

/// The mouse acts on a branch at its pill.
#[gpui::test]
fn a_pill_picks_the_newest_commit_and_opens_the_branch_menu(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let pill = ui.pill(lane::DEVELOP);
    let name = ui.st().lanes[lane::DEVELOP].name.clone();
    ui.click(&format!("branch-{name}"));
    let head = head_of(&ui.st().commits, lane::DEVELOP).unwrap().id.clone();
    assert_eq!(ui.st().sel, Selection::Commit(head));
    ui.right_click(pill.center());
    let menu = ui.st().ctx.clone().unwrap();
    assert_eq!((menu.lane, menu.id), (Some(lane::DEVELOP), None));
}

#[gpui::test]
fn double_clicking_a_pill_checks_the_branch_out(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let target = if ui.st().head == lane::MAIN {
        lane::DEVELOP
    } else {
        lane::MAIN
    };
    let at = ui.pill(target).center();
    ui.double_click(at);
    let st = ui.st();
    // The demo has local changes, so checkout either switches or asks how to carry them.
    assert!(st.head == target || st.co_target == Some(target) || st.modal.is_some());
}

/// The demo's branch that another worktree has: its pill carries the mark, and a double-click
/// offers to go there.
#[gpui::test]
fn the_pill_of_a_branch_of_another_worktree_is_marked(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let pill = ui.pill(lane::OAUTH);
    let mark = ui.must("branch-feature/oauth-login-elsewhere");
    assert!(pill.left() < mark.left() && mark.right() < pill.right());
    let main = ui.st().lanes[lane::MAIN].name.clone();
    assert!(ui.bounds(&format!("branch-{main}-elsewhere")).is_none());
    let head = ui.st().head;
    ui.double_click(pill.center());
    let s = ui.st();
    assert_eq!((s.head, s.modal, s.co_target), (head, None, None));
    let toast = s.toasts.last().unwrap();
    assert_eq!(
        toast.msg,
        "feature/oauth-login is checked out in the worktree gitaverse-demo-oauth"
    );
    assert_eq!(toast.actions[0].label, "Open it");
}

/// A new worktree's branch stands at a commit of another branch, so it has no line of its own: its
/// pill does what its row in the left panel does. So does that of a remote's branch.
#[gpui::test]
fn the_pill_of_a_branch_without_a_line_has_its_menu_and_checks_out(cx: &mut TestAppContext) {
    let snap = snapshot();
    let folder = |path: &str, branch: &str| Worktree {
        path: path.to_owned(),
        branch: Some(branch.to_owned()),
        is_current: path == snap.path,
        is_main: path == snap.path,
        ..Worktree::default()
    };
    let bridge = FakeBridge::new();
    {
        let mut b = bridge.lock();
        let at = snap.commits[1].id.clone();
        let mut login = snap.branches[0].clone();
        login.name = "login".to_owned();
        login.current = false;
        b.snap.branches.push(login);
        b.snap.lanes.truncate(1);
        b.snap.commits.retain(|c| c.lane == 0);
        b.snap.refs = ["login", "origin/topic"]
            .map(|name| BranchRef {
                name: name.to_owned(),
                at: at.clone(),
            })
            .into();
        let list = vec![
            folder(&snap.path, "main"),
            folder("/home/ana/code/shop-login", "login"),
        ];
        b.worktrees.lists.insert(snap.repo_id.clone(), Ok(list));
    }
    let mut ui = open_over(cx, initial_state(true), Some(Arc::clone(&bridge)));
    let open = ui.store.open_repository(&snap.path);
    ui.window.executor().spawn(open).detach();
    ui.settle();
    let index = |ui: &mut Ui<'_>, name: &str| {
        (0..10)
            .map(|row| format!("name-{row}-{name}"))
            .find(|id| ui.bounds(id).is_some())
            .unwrap_or_else(|| panic!("no pill of {name}"))
    };
    let (login, topic) = (index(&mut ui, "login"), index(&mut ui, "origin/topic"));
    assert!(ui.bounds(&format!("{login}-elsewhere")).is_some());
    assert!(ui.bounds(&format!("{topic}-elsewhere")).is_none());

    for (pill, name, remote) in [(&login, "login", None), (&topic, "topic", Some("origin"))] {
        let at = ui.must(pill).center();
        ui.right_click(at);
        let s = ui.st();
        let menu = s.branch_menu.as_ref().expect("the menu of the branch");
        assert_eq!((menu.name.as_str(), menu.remote.as_deref()), (name, remote));
        assert_eq!(s.ctx, None);
        ui.store.close_menus();
        ui.settle();
    }

    let at = ui.must(&login).center();
    ui.double_click(at);
    assert_eq!(
        ui.st().toasts.last().unwrap().msg,
        "login is checked out in the worktree shop-login"
    );
    assert!(bridge.ops().is_empty(), "git is not asked");
    let at = ui.must(&topic).center();
    ui.double_click(at);
    let ops = bridge.ops();
    assert!(
        matches!(&ops[..], [RepoOp::Checkout { target, .. }] if target == "topic"),
        "{ops:?}"
    );
}

/// The list must not move under the pointer between the two clicks: the second one would check out
/// the branch that came to stand there.
#[gpui::test]
fn double_clicking_a_pill_that_is_partly_cut_off_checks_out_its_branch(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, many_lanes(48));
    ui.store.update(|s| {
        s.wip.clear();
        true
    });
    let mut tried = 0;
    for height in (548_u16..604).step_by(4) {
        ui.resize(WIDTH, f32::from(height));
        let area = ui.must("graph-canvas");
        let bottom = area.bottom();
        let cut = (1..48).find_map(|k| {
            let pill = ui.bounds(&format!("branch-topic/{k}"))?;
            (pill.top() + px(3.0) < bottom && pill.bottom() > bottom).then_some((k, pill))
        });
        let Some((k, pill)) = cut else { continue };
        tried += 1;
        let scroll = ui.scroll().rows;
        ui.double_click(point(pill.center().x, pill.top() + px(2.0)));
        ui.wait(1000);
        let st = ui.st();
        assert_eq!(st.lanes[st.head].name, format!("topic/{k}"), "{height}");
        assert_eq!(ui.scroll().rows, scroll, "{height}");
    }
    assert!(tried > 2, "{tried}");
}

/// Also when something else moves the rows between the clicks.
#[gpui::test]
fn a_second_click_on_another_pill_checks_nothing_out(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, many_lanes(48));
    ui.store.update(|s| {
        s.wip.clear();
        true
    });
    ui.settle();
    let (first, second) = (ui.pill(47).center(), ui.pill(46).center());
    ui.press(first, MouseButton::Left, 1);
    ui.release(first, MouseButton::Left, 1);
    ui.press(second, MouseButton::Left, 2);
    ui.release(second, MouseButton::Left, 2);
    ui.wait(1000);
    assert_eq!(ui.st().head, 0);
    assert_eq!(ui.st().sel, Selection::Commit("s190".to_owned()));
}

/// Several merged branches share a lane: each pill stands for its own commit.
#[gpui::test]
fn the_pill_of_merged_work_picks_its_own_commit(cx: &mut TestAppContext) {
    let mut state = many_lanes(3);
    let tips = ["s2".to_owned(), "s8".to_owned()];
    state.lanes[2].kind = Some(LaneKind::Merged);
    state.lanes[2].names = vec!["old/one".to_owned(), "new/two".to_owned()];
    state.lanes[2].tips = tips.to_vec();
    let mut ui = open_with(cx, state);
    for (name, tip) in ["old/one", "new/two"].into_iter().zip(tips) {
        ui.click(&format!("branch-{name}"));
        assert_eq!(ui.st().sel, Selection::Commit(tip));
    }
}

/// Resting on the name of a branch, or on its mark, dims the other branches; passing over it does
/// not.
#[gpui::test]
fn resting_on_a_pill_or_a_mark_lights_its_branch(cx: &mut TestAppContext) {
    let mut ui = open_short(cx);
    let away = point(px(5.0), px(5.0));
    let pill = ui.pill(lane::DEVELOP).center();
    ui.move_to(pill);
    ui.wait(50);
    assert_eq!(ui.st().hover_lane, None);
    ui.move_to(away);
    ui.wait(1000);
    assert_eq!(ui.st().hover_lane, None);
    ui.move_to(pill);
    ui.wait(1000);
    assert_eq!(ui.st().hover_lane, Some(lane::DEVELOP));
    // The wheel takes the pill away: nothing stays dimmed.
    ui.wheel(pill, -100_000.0, Modifiers::none());
    assert_eq!(ui.st().hover_lane, None);
    let mark = ui.must(&format!("lane-mark-{}-0", lane::MAIN)).center();
    ui.move_to(mark);
    ui.wait(1000);
    assert_eq!(ui.st().hover_lane, Some(lane::MAIN));
    ui.move_to(away);
    assert_eq!(ui.st().hover_lane, None);
}

/// Merged work is no branch: its pill picks and opens its menu, but it can't be checked out nor
/// take part in a merge.
#[gpui::test]
fn the_pill_of_merged_work_cannot_be_dragged_nor_checked_out(cx: &mut TestAppContext) {
    let mut state = initial_state(false);
    state.lanes[lane::CRLF].kind = Some(LaneKind::Merged);
    state.lanes[lane::CRLF].conflict = None;
    let mut ui = open_with(cx, state);
    let head = ui.st().head;
    let (from, to) = (
        ui.pill(lane::CRLF).center(),
        ui.pill(lane::DEVELOP).center(),
    );
    ui.double_click(from);
    let st = ui.st();
    assert_eq!((st.head, st.co_target), (head, None));
    ui.drag(from, to);
    assert_eq!(ui.st().drag_over, None);
    ui.release(to, MouseButton::Left, 1);
    assert_eq!(ui.st().drop, None);
}

/// The branch to drop on may be far away: near an edge the list moves under the pill.
#[gpui::test]
fn a_pill_held_near_an_edge_scrolls_the_list(cx: &mut TestAppContext) {
    let mut ui = open_short(cx);
    let area = ui.must("graph-canvas");
    let head = ui.st().head;
    let from = ui.pill(head).center();
    ui.drag(from, point(from.x, area.bottom() - px(3.0)));
    ui.wait(200);
    let down = ui.scroll().rows;
    assert!(down > 3.0 * ROW, "{down}");
    // Away from the edge it rests.
    ui.window.simulate_mouse_move(
        point(from.x, area.center().y),
        MouseButton::Left,
        Modifiers::none(),
    );
    ui.wait(100);
    let rests = ui.scroll().rows;
    ui.wait(200);
    assert_eq!(ui.scroll().rows, rests);
    // Near the top it moves up again, and letting go ends it.
    ui.window.simulate_mouse_move(
        point(from.x, area.top() + px(3.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    ui.wait(64);
    let up = ui.scroll().rows;
    assert!(up < rests, "{up} from {rests}");
    ui.release(point(from.x, area.top() + px(3.0)), MouseButton::Left, 1);
    ui.wait(32);
    let ended = ui.scroll().rows;
    ui.wait(500);
    assert_eq!(ui.scroll().rows, ended);
}

// ------------------------------------------------------------------ moving around

#[gpui::test]
fn dragging_pans_and_picks_nothing(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, many_lanes(60));
    ui.resize(900.0, SHORT_HEIGHT);
    ui.wheel(point(px(300.0), px(200.0)), -300.0, Modifiers::none());
    let (start, sel) = (ui.scroll(), ui.st().sel.clone());
    assert_eq!((start.rows, start.lanes), (300.0, 0.0));
    let from = point(px(300.0), px(200.0));
    let to = point(px(240.0), px(120.0));
    ui.drag(from, to);
    ui.release(to, MouseButton::Left, 1);
    assert_eq!(
        ui.scroll(),
        Scroll {
            rows: 380.0,
            lanes: 60.0
        }
    );
    assert_eq!(ui.st().sel, sel);
}

/// The wheel moves through time; Shift with the wheel, or a sideways scroll, moves the lanes
/// while they don't all fit.
#[gpui::test]
fn the_wheel_moves_through_time_and_with_shift_over_the_lanes(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, many_lanes(60));
    ui.resize(900.0, SHORT_HEIGHT);
    let at = ui.must("graph-canvas").center();
    ui.wheel(at, -50.0, Modifiers::none());
    assert_eq!((ui.scroll().rows, ui.scroll().lanes), (50.0, 0.0));
    ui.wheel(at, 500.0, Modifiers::none());
    assert_eq!(ui.scroll().rows, 0.0, "never above the top");
    ui.wheel(at, -40.0, Modifiers::shift());
    assert_eq!((ui.scroll().rows, ui.scroll().lanes), (0.0, 40.0));
    ui.window.simulate_event(ScrollWheelEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(-30.0), px(4.0))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
    });
    ui.settle();
    assert_eq!((ui.scroll().rows, ui.scroll().lanes), (0.0, 70.0));
    // To the end, and no further.
    ui.wheel(at, -100_000.0, Modifiers::none());
    ui.wheel(at, -100_000.0, Modifiers::shift());
    let layout = ui.view.read_with(ui.window, |v, _| *v.layout().unwrap());
    assert_eq!(ui.scroll().lanes, layout.max_lanes_scroll());
    assert!(ui.in_view("row-s0"));

    // Where all lanes fit, there is nothing to move and no scrollbar.
    let mut ui = open_short(cx);
    let at = ui.must("graph-canvas").center();
    ui.wheel(at, -40.0, Modifiers::shift());
    assert_eq!(ui.scroll().lanes, 0.0);
    assert!(ui.bounds("lanes-scrollbar").is_none());
}

/// The time under the pointer stays there while the wheel zooms; the buttons keep the top row.
#[gpui::test]
fn ctrl_wheel_zooms_on_the_pointer(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, long_history(300));
    ui.resize(WIDTH, 700.0);
    let area = ui.must("graph-canvas");
    ui.wheel(area.center(), -1_400.0, Modifiers::none());
    let pointer = point(area.center().x, area.top() + px(280.0));
    let row_at = |ui: &mut Ui<'_>, y: f64| {
        let row = ui.view.read_with(ui.window, |v, _| v.layout().unwrap().row);
        (ui.scroll().rows + y) / row
    };
    let before = row_at(&mut ui, 280.0);
    ui.wheel(pointer, 120.0, Modifiers::control());
    assert!((ui.st().zoom - 1.1).abs() < 1e-9);
    assert!((row_at(&mut ui, 280.0) - before).abs() < 0.01);
    ui.wheel(pointer, -120.0, Modifiers::command());
    assert!((ui.st().zoom - 1.0).abs() < 1e-9);
    assert!((row_at(&mut ui, 280.0) - before).abs() < 0.01);
    let top = row_at(&mut ui, 0.0);
    ui.click("zoom-in");
    assert!((row_at(&mut ui, 0.0) - top).abs() < 0.01);
}

#[gpui::test]
fn the_scrollbars_drag_the_rows_and_the_lanes(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, many_lanes(60));
    ui.resize(900.0, SHORT_HEIGHT);
    let sel = ui.st().sel.clone();
    let from = ui.must("rows-scrollbar").center();
    let to = point(from.x, from.y + px(30.0));
    ui.drag(from, to);
    ui.release(to, MouseButton::Left, 1);
    // One pixel of the track is more than one pixel of the rows.
    let rows = ui.scroll().rows;
    assert!(rows > 30.0, "{rows}");
    let from = ui.must("lanes-scrollbar").center();
    let to = point(from.x + px(20.0), from.y);
    ui.drag(from, to);
    ui.release(to, MouseButton::Left, 1);
    assert!(ui.scroll().lanes > 20.0);
    assert_eq!((ui.scroll().rows, &ui.st().sel), (rows, &sel));
}

/// A commit picked elsewhere scrolls only when its row is not in view, and then centres it.
#[gpui::test]
fn picking_a_commit_scrolls_only_when_its_row_is_out_of_view(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, long_history(300));
    ui.resize(WIDTH, 700.0);
    assert_eq!(ui.scroll().rows, 0.0, "a repository opens at the top");
    ui.store.select("s290");
    ui.settle();
    assert_eq!(ui.scroll().rows, 0.0);
    ui.store.select("s200");
    ui.settle();
    let (row, area) = (ui.must("row-s200"), ui.must("graph-canvas"));
    assert!((f32::from(row.center().y - area.center().y)).abs() < 1.0);
    let rows = ui.scroll().rows;
    ui.store.select("s196");
    ui.settle();
    assert_eq!(ui.scroll().rows, rows);
}

/// A click in the list is not elsewhere: the row it was on stays under the pointer.
#[gpui::test]
fn a_click_on_a_row_that_is_partly_cut_off_moves_no_row(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, long_history(300));
    ui.resize(WIDTH, 700.0);
    let at = ui.must("graph-canvas").center();
    ui.wheel(at, -45.0, Modifiers::none());
    let area = ui.must("graph-canvas");
    for y in [area.top() + px(3.0), area.bottom() - px(3.0)] {
        ui.window
            .simulate_click(point(at.x - px(300.0), y), Modifiers::none());
        ui.settle();
        let Selection::Commit(id) = ui.st().sel.clone() else {
            panic!("a commit is picked");
        };
        assert!(!ui.in_view(&format!("row-{id}")));
        assert_eq!(ui.scroll().rows, 45.0);
    }
}

/// The lines move sideways only as far as it takes to show the star, not to the other end.
#[gpui::test]
fn picking_a_commit_moves_the_lanes_no_further_than_it_takes(cx: &mut TestAppContext) {
    let mut ui = open_with(cx, many_lanes(60));
    ui.resize(900.0, SHORT_HEIGHT);
    let layout = ui.view.read_with(ui.window, |v, _| *v.layout().unwrap());
    let x = |column| layout.column_x(column, 0.0) - layout.lanes.x;
    let column = |ui: &mut Ui<'_>, id: &str| {
        let star = ui.must(&format!("star-{id}")).center().x - ui.must("graph-canvas").left();
        layout.column_at(f64::from(f32::from(star)), ui.scroll().lanes)
    };
    // The newest commit stands beside HEAD's lane, the ones below it further and further right.
    ui.store.select("s200");
    ui.settle();
    let at = ui.scroll().lanes;
    let own = column(&mut ui, "s200").unwrap();
    assert!(at > 0.0, "it was out of view");
    let beyond = x(own) + layout.star / 2.0 + 2.0 * layout.gap - layout.lanes.width;
    assert!((at - beyond).abs() < 0.01, "{at} {beyond}");
    // The next ones are in view: the lines rest.
    ui.store.select("s202");
    ui.settle();
    assert_eq!(ui.scroll().lanes, at);
}

/// New commits come in at the top and older ones at the end; whoever reads in between keeps
/// reading the same commits.
#[gpui::test]
fn new_and_older_commits_do_not_move_what_is_being_read(cx: &mut TestAppContext) {
    let mut state = long_history(300);
    state.commits = state.commits[50..].to_vec().into();
    let mut ui = open_with(cx, state);
    ui.resize(WIDTH, 700.0);
    let at = ui.must("graph-canvas").center();
    ui.wheel(at, -1_000.0, Modifiers::none());
    let before = ui.row_top("s260");
    for (commits, what) in [
        (long_history(300).commits, "older ones"),
        (long_history(310).commits, "new ones"),
    ] {
        ui.store.update(|s| {
            s.commits = commits;
            true
        });
        ui.settle();
        assert!((ui.row_top("s260") - before).abs() < 0.5, "{what}");
    }
    // At the top it stays at the top.
    ui.wheel(at, 100_000.0, Modifiers::none());
    ui.store.update(|s| {
        s.commits = long_history(320).commits;
        true
    });
    ui.settle();
    assert_eq!(ui.scroll().rows, 0.0);
    assert!(ui.in_view("row-s319"));
}

/// Over every lane that comes from above the view stands a mark that leads to its newest commit.
#[gpui::test]
fn a_mark_over_a_lane_goes_to_its_newest_commit(cx: &mut TestAppContext) {
    let mut ui = open_short(cx);
    let newest = head_of(&ui.st().commits, lane::MAIN).unwrap().id.clone();
    let mark = format!("lane-mark-{}-0", lane::MAIN);
    assert!(ui.bounds(&mark).is_none(), "its name is in view");
    let at = ui.must("graph-canvas").center();
    ui.wheel(at, -100_000.0, Modifiers::none());
    assert!(!ui.in_view(&format!("row-{newest}")));
    let (bounds, titles) = (ui.must(&mark), ui.must("graph-titles"));
    assert!(bounds.top() >= titles.top() && bounds.bottom() <= titles.bottom());
    ui.click(&mark);
    assert_eq!(ui.st().sel, Selection::Commit(newest.clone()));
    assert!(ui.in_view(&format!("row-{newest}")));
}

/// Go to branch reaches a hidden branch: it comes back, and its newest commit is picked.
#[gpui::test]
fn going_to_a_hidden_branch_shows_it_again(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.click("chip-focus-head");
    let newest = head_of(&ui.st().commits, lane::MINIMAP).unwrap().id.clone();
    let row = format!("row-{newest}");
    assert!(ui.bounds(&row).is_none());
    ui.store.go_to_lane(lane::MINIMAP);
    ui.settle();
    assert!(!ui.st().focus_head);
    assert!(ui.bounds(&row).is_some());
}

// ------------------------------------------------------------------ narrow panes

/// As the pane gets narrower, the changes go first, then the author, then the time; the summary,
/// the names and the lanes stay, and nothing reaches over its neighbour.
#[gpui::test]
fn a_narrow_pane_drops_columns_in_order(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    let mut last = 4;
    for width in (360_u16..=1512).rev().step_by(16) {
        ui.resize(f32::from(width), HEIGHT);
        let l = ui.view.read_with(ui.window, |v, _| *v.layout().unwrap());
        let shown = [l.time.is_some(), l.author.is_some(), l.changes.is_some()];
        let step = match shown {
            [true, true, true] => 3,
            [true, true, false] => 2,
            [true, false, false] => 1,
            [false, false, false] => 0,
            other => panic!("{width}: {other:?}"),
        };
        assert!(step <= last, "{width}");
        last = step;
        let area = ui.must("graph-canvas");
        let text_end = area.left() + px(num(l.text.x + l.text.width));
        let lanes_end = area.left() + px(num(l.lanes.x + l.lanes.width));
        for li in 0..ui.st().lanes.len() {
            let name = ui.st().lanes[li].name.clone();
            if let Some(pill) = ui.bounds(&format!("branch-{name}")) {
                assert!(pill.right() <= text_end + px(0.5), "{width}: {name}");
                assert!(pill.left() >= area.left() + px(num(l.text.x)) - px(0.5));
            }
        }
        for c in &*ui.st().commits.clone() {
            let star = ui.must(&format!("star-{}", c.id));
            assert!(star.left() >= text_end, "{width}: {}", c.id);
            assert!(star.right() <= lanes_end + px(4.0), "{width}: {}", c.id);
        }
    }
    assert_eq!(last, 0, "at 360 px the three are gone");
}

fn num(v: f64) -> f32 {
    #[expect(clippy::cast_possible_truncation, reason = "a position on screen")]
    let v = v as f32;
    v
}

/// Another tab starts at its own top.
#[gpui::test]
fn another_tab_starts_at_the_top(cx: &mut TestAppContext) {
    let mut ui = open_short(cx);
    let at = ui.must("graph-canvas").center();
    ui.wheel(at, -200.0, Modifiers::none());
    assert!(ui.scroll().rows > 0.0);
    ui.store.update(|s| {
        let mut other = s.tabs[s.active].clone();
        other.id = "another".to_owned();
        s.tabs.push(other);
        s.active = s.tabs.len() - 1;
        s.sel = Selection::Wip;
        true
    });
    ui.settle();
    assert_eq!(ui.scroll(), Scroll::default());
}

// ------------------------------------------------------------------ the rest

#[gpui::test]
fn header_toggles_focus_head_and_star_size(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.click("chip-focus-head");
    assert!(ui.st().focus_head);
    ui.click("chip-focus-head");
    assert!(!ui.st().focus_head);
    ui.click("seg-size-files");
    assert_eq!(ui.st().size_by, gitaverse_ui_model::SizeBy::Files);
    ui.click("seg-size-uniform");
    assert_eq!(ui.st().size_by, gitaverse_ui_model::SizeBy::Uniform);
}

/// The button in the header and the row after the oldest commit load older commits.
#[gpui::test]
fn older_commits_are_loaded_from_the_header_and_from_the_last_row(cx: &mut TestAppContext) {
    for control in ["button-load-older-head", "load-older"] {
        let mut ui = open(cx);
        let loaded = ui.st().loaded;
        let last = ui.must("row-c0").bottom();
        assert_eq!(ui.must("load-older").top(), last);
        ui.click(control);
        ui.wait(2000);
        assert!(
            ui.st().loaded > loaded || ui.st().op.is_some() || !ui.st().toasts.is_empty(),
            "{control}"
        );
    }
}

#[gpui::test]
fn the_working_changes_and_the_stashes_act_on_click(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    // The ring and the diamond lie in their rows, which take the click.
    for wip in ["wip-node", "row-wip"] {
        ui.click(&format!("star-{ELECTRON}"));
        ui.click(wip);
        assert_eq!(ui.st().sel, Selection::Wip);
    }
    let (diamond, row) = (ui.must("stash-0"), ui.must("row-stash-0"));
    assert!(row.contains(&diamond.center()));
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

/// Without room for a pill of its own the sign stands in the branch's pill, and still works.
#[gpui::test]
fn the_conflict_sign_in_a_narrow_pane_starts_the_rebase(cx: &mut TestAppContext) {
    let mut ui = open(cx);
    ui.resize(360.0, 800.0);
    let lane = ui
        .st()
        .lanes
        .iter()
        .position(|l| l.conflict.is_some())
        .unwrap();
    let sign = ui.must(&format!("conflict-{lane}"));
    let pill = ui.pill(lane);
    assert!(pill.contains(&sign.center()), "{sign:?} in {pill:?}");
    ui.click(&format!("conflict-{lane}"));
    ui.wait(3000);
    assert!(ui.st().rebase.is_some() || ui.st().op.is_some());
}

#[gpui::test]
fn the_store_scrolls_the_graph_and_focuses_the_search(cx: &mut TestAppContext) {
    let mut ui = open_short(cx);
    let first = ui
        .st()
        .commits
        .iter()
        .min_by_key(|c| c.seq)
        .unwrap()
        .clone();
    ui.store.select(&first.id);
    ui.settle();
    assert!(ui.in_view(&format!("row-{}", first.id)));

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
    let mut ui = open_with(cx, long_history(100_000));
    // The newest commits are on screen, the oldest are not built at all.
    assert!(ui.bounds("star-s99999").is_some());
    assert!(ui.bounds("row-s99999").is_some());
    assert!(ui.bounds("row-s0").is_none());
    // Hovering re-renders without walking the history.
    let star = ui.must("star-s99990");
    let started = Instant::now();
    ui.move_to(star.center());
    assert_eq!(ui.st().hover_node.as_deref(), Some("s99990"));
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// rust-coding-standards.md §15.5 and ADR-0004 decision 9: only the visible commits have an
/// accessible item, so moving through the history with the keyboard scrolls the graph and the
/// picked commit (the list's active descendant) is always built, even hundreds of rows away from
/// where the walk started.
#[gpui::test]
fn walking_a_hundred_thousand_commits_with_the_keyboard_keeps_the_picked_row_built(
    cx: &mut TestAppContext,
) {
    let mut ui = open_with(cx, long_history(100_000));
    ui.store.select("s99999");
    ui.settle();
    for step in 1..=60_u32 {
        handle_key(&ui.store, &KeyInput::new("ArrowDown").shift());
        ui.settle();
        let id = format!("s{}", 99_999 - 6 * step);
        assert_eq!(ui.st().sel, Selection::Commit(id.clone()), "step {step}");
        assert!(ui.in_view(&format!("row-{id}")), "step {step}: {id}");
    }
    // 360 rows down: the first view's rows are gone.
    assert!(ui.bounds("row-s99999").is_none());

    // Down and Up go to the rows beside it.
    for (key, id) in [("ArrowDown", "s99638"), ("ArrowUp", "s99639")] {
        handle_key(&ui.store, &KeyInput::new(key));
        ui.settle();
        assert_eq!(ui.st().sel, Selection::Commit(id.to_owned()));
        assert!(ui.in_view(&format!("row-{id}")));
    }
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
    let store = store_over(cx, initial_state(false), None);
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

/// The background load has the sizes of the newest commits only. Further down the Changes column
/// fills once the rows rest, and a resting view asks for nothing more.
#[gpui::test]
fn sizes_load_for_the_rows_that_rest_on_screen(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    let commits = 2_000_u64;
    {
        let mut b = bridge.lock();
        b.snap.lanes.truncate(1);
        b.snap.refs.clear();
        b.snap.commits = (1..=commits)
            .map(|k| Commit {
                id: oid(k),
                parents: if k == 1 { Vec::new() } else { vec![oid(k - 1)] },
                msg: format!("Commit {k}"),
                author: "ana@example.dev".to_owned(),
                seq: u32::try_from(k).unwrap(),
                ts: 1_700_000_000_000 + i64::try_from(k).unwrap() * 3_600_000,
                ..Commit::default()
            })
            .collect();
    }
    let path = bridge.lock().snap.path.clone();
    let mut ui = open_over(cx, initial_state(true), Some(Arc::clone(&bridge)));
    let open = ui.store.open_repository(&path);
    ui.window.executor().spawn(open).detach();
    ui.settle();
    ui.wait(1_000);
    let asked = || bridge.lock().churn_calls.len();
    // The first screen and the one below it are among the newest.
    let newest = asked();
    let on_screen = |ui: &mut Ui<'_>| -> Vec<String> {
        let ids: Vec<String> = (1..=commits).map(oid).collect();
        ids.into_iter()
            .filter(|id| ui.bounds(&format!("row-{id}")).is_some())
            .collect()
    };
    let known = |ui: &Ui<'_>, id: &str| ui.st().loaded_churn(id).is_some();

    let at = ui.must("graph-canvas").center();
    ui.wheel(at, -30_000.0, Modifiers::none());
    ui.wait(100);
    ui.wheel(at, -300.0, Modifiers::none());
    ui.wait(100);
    assert_eq!(asked(), newest, "the rows still move");
    ui.wait(60);
    let rows = on_screen(&mut ui);
    assert!(rows.len() > 5 && rows.iter().all(|id| known(&ui, id)));
    // The rows in view go first, then one screen more on each side.
    let calls = bridge.lock().churn_calls[newest..].to_vec();
    assert!(rows.contains(&calls[0].1[0]));
    let all: usize = calls.iter().map(|(_, ids)| ids.len()).sum();
    assert!(all > 2 * rows.len() && all <= 3 * (rows.len() + 1), "{all}");

    // At rest nothing happens, whatever else is drawn again.
    let settled = asked();
    ui.move_to(at);
    ui.store.set_window_active(true);
    ui.settle();
    ui.wait(1_000);
    assert_eq!(asked(), settled);
}
