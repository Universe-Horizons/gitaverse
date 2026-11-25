//! The window the overlay view tests drive: every overlay ([`Overlays`]) and the pull options
//! menu over one store, on GPUI's headless test platform (rust-coding-standards.md §15.6).
//!
//! The test platform has no text system (text has no width) and never activates accessibility
//! (`gitaverse-ui-theme`'s canary), so the tests find elements by their debug selectors, check
//! the store's state and which elements are drawn, and check the texts the TS tests read
//! through the functions that produce them (`dialog_title`, `context_entries`, ...).

#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::test_support::FakeBridge;
use gitaverse_ui_model::{
    AppState, AppStore, GitBridge, KeyInput, StoreDeps, ThemeKind, handle_key,
};
use gitaverse_ui_overlays::{Modals, Overlays};
use gitaverse_ui_theme::StoreHandle;
use gpui::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, div, px, size,
};
use gpui_component::input::InputState;

/// The window's content: a tab stop standing for the rest of the window (the title bar's tab
/// strip, which comes first in the real window's tab order) and the overlays on top, as
/// `gitaverse-desktop` composes them. The window itself is GPUI Kit's `Root`, as in the app:
/// its Tab binding is what moves focus between tab stops.
pub(crate) struct Root {
    pub(crate) overlays: Entity<Overlays>,
    pub(crate) background: FocusHandle,
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("background-tab")
                    .track_focus(&self.background)
                    .w(px(40.0))
                    .h(px(20.0)),
            )
            .child(self.overlays.clone())
    }
}

pub(crate) struct Win<'a> {
    pub(crate) store: Arc<AppStore>,
    pub(crate) clock: FakeClock,
    pub(crate) bridge: Option<Arc<FakeBridge>>,
    pub(crate) root: Entity<Root>,
    pub(crate) window: &'a mut VisualTestContext,
}

/// Opens a desktop-sized window (1440 × 900, as the TS tests) over the demo, or over real
/// repositories behind `bridge` after the window's start-up (TS `store.start()`).
pub(crate) fn open(cx: &mut TestAppContext, bridge: Option<Arc<FakeBridge>>) -> Win<'_> {
    open_with(cx, bridge, |_| {})
}

/// [`open`], with `prepare` run on the store before its start-up (the desktop's set-up: the
/// release notes, the session options).
pub(crate) fn open_with(
    cx: &mut TestAppContext,
    bridge: Option<Arc<FakeBridge>>,
    prepare: impl FnOnce(&AppStore),
) -> Win<'_> {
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
    prepare(&store);
    if bridge.is_some() {
        store.spawn(store.start());
    }
    cx.update(|cx| {
        gitaverse_ui_theme::init(cx, ThemeKind::Dark);
        gitaverse_ui_overlays::focus::bind_keys(cx);
    });
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let mut content = None;
    let (_, window) = cx.add_window_view(|window, cx| {
        let root = cx.new(|cx| Root {
            overlays: cx.new(|cx| Overlays::new(&handle, window, cx)),
            background: cx.focus_handle().tab_stop(true),
        });
        content = Some(root.clone());
        gpui_component::Root::new(root, window, cx)
    });
    let root = content.expect("the window's content");
    window.simulate_resize(size(px(1440.0), px(900.0)));
    window.run_until_parked();
    let mut win = Win {
        store,
        clock,
        bridge,
        root,
        window,
    };
    win.settle();
    win
}

pub(crate) fn leak(s: impl Into<String>) -> &'static str {
    Box::leak(s.into().into_boxed_str())
}

impl Win<'_> {
    pub(crate) fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    /// Runs spawned work and repaints until nothing is left (TS `await settle()`).
    pub(crate) fn settle(&mut self) {
        // The test platform draws every window an update dirtied; nothing is drawn by hand.
        for _ in 0..3 {
            self.window.run_until_parked();
        }
    }

    pub(crate) fn has(&mut self, selector: &str) -> bool {
        self.window.debug_bounds(leak(selector)).is_some()
    }

    pub(crate) fn bounds(&mut self, selector: &str) -> gpui::Bounds<gpui::Pixels> {
        self.window
            .debug_bounds(leak(selector))
            .unwrap_or_else(|| panic!("no element {selector}"))
    }

    pub(crate) fn click(&mut self, selector: &str) {
        let center = self.bounds(selector).center();
        self.window.simulate_click(center, Modifiers::none());
        self.settle();
    }

    /// Changes the state as a view of another crate would (the graph's right click, a tab).
    pub(crate) fn set(&mut self, f: impl FnOnce(&mut AppState)) {
        self.store.update(|s| {
            f(s);
            true
        });
        self.settle();
    }

    /// A key press as the window's keyboard handler in `gitaverse-desktop` receives it.
    pub(crate) fn press_window(&mut self, key: &KeyInput) {
        handle_key(&self.store, key);
        self.settle();
    }

    /// A key press on whatever has focus.
    pub(crate) fn keys(&mut self, keystrokes: &str) {
        self.window.simulate_keystrokes(keystrokes);
        self.settle();
    }

    pub(crate) fn toasts(&self) -> Vec<String> {
        self.st().toasts.iter().map(|t| t.msg.clone()).collect()
    }

    pub(crate) fn modals(&mut self) -> Entity<Modals> {
        self.root
            .read_with(self.window, |r, cx| r.overlays.read(cx).modals().clone())
    }

    /// The open dialog's field `name` (see `Modals::text_field`).
    pub(crate) fn field(&mut self, name: &str) -> Entity<InputState> {
        let modals = self.modals();
        modals
            .read_with(self.window, |m, _| m.text_field(name))
            .unwrap_or_else(|| panic!("no field {name}"))
    }

    pub(crate) fn value(&mut self, input: &Entity<InputState>) -> String {
        input.read_with(self.window, |i, _| i.value().to_string())
    }

    pub(crate) fn is_focused(&mut self, input: &Entity<InputState>) -> bool {
        let input = input.clone();
        self.window.update(|window, cx| {
            gpui::Focusable::focus_handle(input.read(cx), cx).contains_focused(window, cx)
        })
    }

    /// Replaces the text of `input` with `text`, typed (TS `fireEvent.change`).
    pub(crate) fn type_into(&mut self, input: &Entity<InputState>, text: &str) {
        let input = input.clone();
        self.window.update(|window, cx| {
            input.update(cx, |state, cx| {
                state.focus(window, cx);
                state.select_all(window, cx);
            });
        });
        self.settle();
        self.window.simulate_input(text);
        self.settle();
    }

    /// Presses and releases one key on whatever has focus (GPUI turns Enter or Space on a
    /// focused button into a click on release).
    pub(crate) fn press(&mut self, key: &str) {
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
    pub(crate) fn type_text(&mut self, text: &str) {
        self.window.simulate_input(text);
        self.settle();
    }
}
