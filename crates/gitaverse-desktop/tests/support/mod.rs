//! The harness of the whole-window tests: the desktop window (`DesktopWindow` inside GPUI Kit's
//! `Root`, as `gitaverse_desktop::run` opens it) over one store, on GPUI's headless test
//! platform (rust-coding-standards.md §15.6).
//!
//! The store's async work runs on the test executor and its timers on a [`FakeClock`] (TS
//! `ManualClock`), both driven on the test thread. The test platform has no accessibility tree
//! (`gitaverse-ui-theme`'s canary), so tests find elements by the debug selectors the views set
//! (the shown text is part of the selector where the TS test read a text) and check the store's
//! state.

#![allow(dead_code, unreachable_pub)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_desktop::DesktopWindow;
use gitaverse_testing::FakeClock;
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::imagination::MemoryImaginationFs;
use gitaverse_ui_model::test_support::FakeBridge;
use gitaverse_ui_model::{AppState, AppStore, GitBridge, StoreDeps, ThemeKind};
use gitaverse_ui_theme::StoreHandle;
use gpui::{
    AppContext as _, Bounds, Entity, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, Pixels,
    ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext, WindowBounds, WindowOptions,
    point, px, size,
};
use gpui_component::input::InputState;

/// A desktop-sized window (TS tests: `innerWidth` 1440).
pub const WIDTH: f32 = 1440.0;
pub const HEIGHT: f32 = 900.0;

/// The window and what drives it.
pub struct Win<'a> {
    pub store: Arc<AppStore>,
    pub clock: FakeClock,
    pub bridge: Option<Arc<FakeBridge>>,
    pub view: Entity<DesktopWindow>,
    pub window: &'a mut VisualTestContext,
    /// Imagination's files for real repositories (in memory).
    pub imagination_files: MemoryImaginationFs,
}

/// The demo window (TS `renderApp`: `new AppStore(clock)`, no bridge).
pub fn demo(cx: &mut TestAppContext) -> Win<'_> {
    open_sized(cx, None, WIDTH)
}

/// The desktop app's window over real repositories behind a fake bridge (TS `AppReal`).
pub fn real(cx: &mut TestAppContext, bridge: Arc<FakeBridge>) -> Win<'_> {
    open_sized(cx, Some(bridge), WIDTH)
}

/// A window `width` pixels wide, over the demo or the fake bridge.
pub fn open_sized(cx: &mut TestAppContext, bridge: Option<Arc<FakeBridge>>, width: f32) -> Win<'_> {
    open_with(cx, bridge, width, MemoryImaginationFs::new())
}

/// [`open_sized`] with Imagination's files for real repositories already holding drawings.
pub fn open_with(
    cx: &mut TestAppContext,
    bridge: Option<Arc<FakeBridge>>,
    width: f32,
    imagination_files: MemoryImaginationFs,
) -> Win<'_> {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let executor = cx.executor();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: bridge.clone().map(|b| b as Arc<dyn GitBridge>),
        spawn: Arc::new(move |future| executor.spawn(future).detach()),
    });
    cx.update(|cx| gitaverse_desktop::init(cx, ThemeKind::Dark));
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let mut view = None;
    // Imagination's files in memory (GPUI's test scheduler allows no wake-ups from the OS
    // port's threads).
    let files = Arc::new(imagination_files.clone());
    let window = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.0), px(0.0)),
                    size(px(width), px(HEIGHT)),
                ))),
                ..WindowOptions::default()
            },
            |window, cx| {
                let root = cx.new(|cx| DesktopWindow::new(handle, files, window, cx));
                view = Some(root.clone());
                cx.new(|cx| gpui_component::Root::new(root, window, cx))
            },
        )
        .unwrap()
    });
    let window = VisualTestContext::from_window(*window, cx).into_mut();
    let mut win = Win {
        store,
        clock,
        bridge,
        view: view.unwrap(),
        window,
        imagination_files,
    };
    win.settle();
    win
}

/// A selector as `debug_bounds` wants it.
pub fn leak(s: impl Into<String>) -> &'static str {
    Box::leak(s.into().into_boxed_str())
}

impl Win<'_> {
    pub fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    /// Runs spawned work until nothing is left (TS `await settle()`). The test platform draws
    /// every window a change dirtied; nothing is redrawn by hand, so a view that needs another
    /// frame has to ask for it, as on a real display.
    pub fn settle(&mut self) {
        for _ in 0..3 {
            self.window.run_until_parked();
        }
    }

    /// Advances the store's clock (TS `clock.advance(ms)`).
    pub fn advance(&mut self, ms: u64) {
        self.clock.advance_ms(ms);
        self.settle();
    }

    pub fn bounds(&mut self, selector: &str) -> Option<Bounds<Pixels>> {
        self.window.debug_bounds(leak(selector))
    }

    /// Whether the element with `selector` is drawn.
    pub fn has(&mut self, selector: &str) -> bool {
        self.bounds(selector).is_some()
    }

    pub fn must(&mut self, selector: &str) -> Bounds<Pixels> {
        self.bounds(selector)
            .unwrap_or_else(|| panic!("no element {selector}"))
    }

    /// Clicks the middle of the element with `selector`.
    pub fn click(&mut self, selector: &str) {
        let center = self.must(selector).center();
        self.window.simulate_click(center, Modifiers::none());
        self.settle();
    }

    /// Wheels `dy` pixels at `at` (negative scrolls down).
    pub fn wheel(&mut self, at: gpui::Point<Pixels>, dy: f32) {
        self.window.simulate_event(ScrollWheelEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
            ..ScrollWheelEvent::default()
        });
        self.settle();
    }

    /// Scrolls the graph until the element with `selector` is inside the graph area (TS tests
    /// clicked without layout; a user scrolls to it first).
    pub fn scroll_rows_to(&mut self, selector: &str) {
        for _ in 0..20 {
            let area = self.must("graph-canvas");
            // Only the rows on screen are built: one that is missing is further down.
            let target = self.window.debug_bounds(leak(selector));
            if target.is_some_and(|t| t.bottom() <= area.bottom() && t.top() >= area.top()) {
                return;
            }
            let dy = if target.is_some_and(|t| t.top() < area.top()) {
                120.0
            } else {
                -120.0
            };
            self.wheel(area.center(), dy);
        }
        panic!("{selector} never scrolled into the graph");
    }

    /// Key presses on whatever has focus, as GPUI parses them (`ctrl-p`, `escape`).
    pub fn keys(&mut self, keystrokes: &str) {
        self.window.simulate_keystrokes(keystrokes);
        self.settle();
    }

    /// Presses and releases one key (GPUI clicks a focused button on the release of Enter).
    pub fn press(&mut self, key: &str) {
        let keystroke = Keystroke::parse(key).unwrap();
        self.window.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        self.window.simulate_event(KeyUpEvent { keystroke });
        self.settle();
    }

    /// Types into whatever has focus.
    pub fn type_text(&mut self, text: &str) {
        self.window.simulate_input(text);
        self.settle();
    }

    /// The messages of the toasts shown.
    pub fn toasts(&self) -> Vec<String> {
        self.st().toasts.iter().map(|t| t.msg.clone()).collect()
    }

    /// The text of a Kit input.
    pub fn value(&mut self, input: &Entity<InputState>) -> String {
        input.read_with(self.window, |i, _| i.value().to_string())
    }

    /// Whether a Kit input has focus.
    pub fn is_focused(&mut self, input: &Entity<InputState>) -> bool {
        let input = input.clone();
        self.window.update(|window, cx| {
            gpui::Focusable::focus_handle(input.read(cx), cx).contains_focused(window, cx)
        })
    }

    /// The fake bridge.
    pub fn bridge(&self) -> &Arc<FakeBridge> {
        self.bridge.as_ref().expect("a window with a bridge")
    }
}
