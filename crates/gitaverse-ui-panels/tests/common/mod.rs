//! The harness of the view tests: the window chrome and side panels of `App.tsx` (title bar,
//! toolbar, banner, left panel | main column | right panel, status bar) over a store, on GPUI's
//! headless test platform (rust-coding-standards.md §15.6).
//!
//! The store runs its async work on a [`ManualExecutor`] and its timers on a [`FakeClock`]
//! (TS `ManualClock` and `settle()`), both driven on the test thread. Like `App.tsx`, the
//! harness applies the state's theme to the window. The test platform has no text system and
//! no accessibility tree (`gitaverse-ui-theme`'s canary), so tests find elements by their debug
//! selectors (the views put the shown text into the selectors of the texts the TS tests read)
//! and check the store's state.

#![allow(dead_code, unreachable_pub)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_model::test_support::{FakeBridge, ManualExecutor};
use gitaverse_ui_model::{AppState, AppStore, GitBridge, RepoSnapshot, StoreDeps, ThemeKind};
use gitaverse_ui_panels::{
    FolderHomeView, LeftPanel, RebaseBanner, RightPanel, StatusBar, TitleBar, Toolbar,
};
use gitaverse_ui_theme::widgets::{Pane, SplitPane};
use gitaverse_ui_theme::{StoreHandle, theme};
use gpui::{
    AppContext as _, Bounds, Context, Entity, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke,
    Modifiers, ParentElement as _, Pixels, Render, ScrollDelta, ScrollWheelEvent, Styled as _,
    TestAppContext, VisualTestContext, Window, div, point, px, size,
};

/// The views of the harness.
pub struct Panels {
    pub left: Entity<LeftPanel>,
    pub right: Entity<RightPanel>,
    title: Entity<TitleBar>,
    toolbar: Entity<Toolbar>,
    banner: Entity<RebaseBanner>,
    status: Entity<StatusBar>,
    /// A folder tab's home (drawn in place of the panels on a folder tab).
    folder: Entity<FolderHomeView>,
    store: Entity<StoreHandle>,
}

impl Panels {
    /// The folder home (drawn on a folder tab).
    pub fn folder_home(&self) -> Entity<FolderHomeView> {
        self.folder.clone()
    }

    fn new(store: Entity<StoreHandle>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        // App.tsx: `document.documentElement.dataset.theme = s.theme`.
        cx.observe(&store, |_, store, cx| {
            let kind = store.read(cx).state().theme;
            if theme(cx).kind != kind {
                gitaverse_ui_theme::set_theme(cx, kind);
            }
            cx.notify();
        })
        .detach();
        Self {
            title: cx.new(|cx| TitleBar::new(store.clone(), cx)),
            toolbar: cx.new(|cx| Toolbar::new(store.clone(), cx)),
            banner: cx.new(|cx| RebaseBanner::new(store.clone(), cx)),
            left: cx.new(|cx| LeftPanel::new(store.clone(), window, cx)),
            right: cx.new(|cx| RightPanel::new(store.clone(), window, cx)),
            folder: cx.new(|cx| FolderHomeView::new(store.clone(), cx)),
            status: cx.new(|cx| StatusBar::new(store.clone(), cx)),
            store,
        }
    }
}

impl Render for Panels {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let t = *theme(cx);
        let store = Arc::clone(self.store.read(cx).store());
        let folder = store.state().active_folder().is_some();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .child(self.title.clone())
            .child(self.toolbar.clone())
            .child(self.banner.clone())
            .child(if folder {
                div().flex_1().min_h_0().child(self.folder.clone())
            } else {
                div().flex_1().min_h_0().child(
                    SplitPane::new("workspace", div().size_full())
                        .start(Pane::new(&store, Panel::Left, self.left.clone()))
                        .end(Pane::new(&store, Panel::Right, self.right.clone())),
                )
            })
            .child(self.status.clone())
    }
}

/// A store with its executor, clock and (for real repositories) fake bridge.
pub struct Fixture {
    pub store: Arc<AppStore>,
    pub ex: ManualExecutor,
    pub clock: FakeClock,
    pub bridge: Option<Arc<FakeBridge>>,
}

impl Fixture {
    /// The demo window (no bridge), or the start screen over `bridge`.
    pub fn new(bridge: Option<Arc<FakeBridge>>) -> Self {
        let clock = FakeClock::starting_at(
            Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
            Duration::ZERO,
        );
        let ex = ManualExecutor::new();
        let store = AppStore::new(StoreDeps {
            clock: Arc::new(clock.clone()),
            bridge: bridge.clone().map(|b| b as Arc<dyn GitBridge>),
            spawn: ex.spawner(),
        });
        Self {
            store,
            ex,
            clock,
            bridge,
        }
    }

    pub fn state(&self) -> Arc<AppState> {
        self.store.state()
    }

    /// The messages of the toasts shown.
    pub fn toasts(&self) -> Vec<String> {
        self.state().toasts.iter().map(|t| t.msg.clone()).collect()
    }

    /// The fake bridge.
    pub fn bridge(&self) -> &Arc<FakeBridge> {
        self.bridge.as_ref().expect("a window with a bridge")
    }
}

/// Opens the panels over `fixture`'s store in a 1440 × 900 window (TS: a desktop-sized
/// window), with GPUI Kit and the dark theme installed.
pub fn open<'a>(
    cx: &'a mut TestAppContext,
    fixture: &Fixture,
) -> (Entity<Panels>, &'a mut VisualTestContext) {
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&fixture.store), cx));
    let (view, window) = cx.add_window_view(|window, cx| Panels::new(handle, window, cx));
    window.simulate_resize(size(px(1440.0), px(900.0)));
    window.run_until_parked();
    (view, window)
}

/// The demo window.
pub fn demo(cx: &mut TestAppContext) -> (Fixture, Entity<Panels>, &mut VisualTestContext) {
    let fixture = Fixture::new(None);
    let (view, window) = open(cx, &fixture);
    (fixture, view, window)
}

/// A window with the repository `shop` open through the fake bridge (TS `openShop`), from
/// `snap` when given.
pub fn shop(
    cx: &mut TestAppContext,
    snap: Option<RepoSnapshot>,
) -> (Fixture, Entity<Panels>, &mut VisualTestContext) {
    let bridge = FakeBridge::new();
    if let Some(snap) = snap {
        bridge.lock().snap = snap;
    }
    let fixture = Fixture::new(Some(bridge));
    fixture
        .ex
        .run(fixture.store.open_repository("/home/ana/code/shop"));
    let (view, window) = open(cx, &fixture);
    settle(window, &fixture);
    (fixture, view, window)
}

/// A selector as `debug_bounds` wants it.
fn sel(selector: &str) -> &'static str {
    Box::leak(selector.to_owned().into_boxed_str())
}

/// The bounds of the element with `selector`, if it is shown.
pub fn bounds(window: &mut VisualTestContext, selector: &str) -> Option<Bounds<Pixels>> {
    window.debug_bounds(sel(selector))
}

/// Whether the element with `selector` is shown.
pub fn shown(window: &mut VisualTestContext, selector: &str) -> bool {
    bounds(window, selector).is_some()
}

/// Clicks the middle of the element with `selector`.
pub fn click(window: &mut VisualTestContext, selector: &str) {
    let b = bounds(window, selector).unwrap_or_else(|| panic!("no element {selector}"));
    window.simulate_click(b.center(), Modifiers::none());
    window.run_until_parked();
}

/// Runs the store's pending work and repaints (TS `await settle()`).
pub fn settle(window: &mut VisualTestContext, fixture: &Fixture) {
    fixture.ex.settle();
    window.run_until_parked();
}

/// Advances the store's clock and repaints (TS `clock.advance(ms)`).
pub fn advance(window: &mut VisualTestContext, fixture: &Fixture, ms: u64) {
    fixture.clock.advance_ms(ms);
    settle(window, fixture);
}

/// Types `text` into the focused input.
pub fn type_text(window: &mut VisualTestContext, text: &str) {
    window.simulate_input(text);
    window.run_until_parked();
}

/// Presses and releases `key` (GPUI clicks the focused element on the release of Enter and
/// Space).
pub fn press(window: &mut VisualTestContext, key: &str) {
    let keystroke = Keystroke::parse(key).unwrap();
    window.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(KeyUpEvent { keystroke });
    window.run_until_parked();
}

/// Moves focus to the next tab stop (Tab) and repaints.
pub fn tab(window: &mut VisualTestContext) {
    window.update(|window, cx| {
        window.focus_next(cx);
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
}

/// Scrolls the element under `selector` by `dy` pixels (negative scrolls down).
pub fn scroll(window: &mut VisualTestContext, selector: &str, dy: f32) {
    let b = bounds(window, selector).unwrap_or_else(|| panic!("no element {selector}"));
    window.simulate_event(ScrollWheelEvent {
        position: b.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
        ..ScrollWheelEvent::default()
    });
    window.run_until_parked();
}
