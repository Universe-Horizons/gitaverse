//! GPUI view tests on the headless test platform (`TestAppContext`, no window server): the
//! store handle notifies its observers and the theme follows `set_theme`
//! (rust-coding-standards.md §15.6).
//!
//! The test scheduler is deterministic and refuses wake-ups from other threads, so these tests
//! change the store on the test thread; `gitaverse-ui-model`'s own tests cover changes from
//! other threads.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_testing::FakeClock;
use gitaverse_ui_model::{AppState, AppStore, StoreDeps, ThemeKind};
use gitaverse_ui_theme::{StoreHandle, Theme, theme};
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Role,
    StatefulInteractiveElement, Styled, TestAppContext, Window, div,
};

fn store() -> Arc<AppStore> {
    AppStore::with_state(
        AppState::start_screen(),
        StoreDeps {
            clock: Arc::new(FakeClock::new()),
            bridge: None,
            spawn: Arc::new(|_| {}),
        },
    )
}

/// A minimal view in the shape every Gitaverse view follows: it observes the store handle and
/// renders from its state, with an accessible role and name on the interactive element.
struct Probe {
    store: Entity<StoreHandle>,
    renders: Arc<AtomicUsize>,
}

impl Probe {
    fn new(
        store: Entity<StoreHandle>,
        renders: Arc<AtomicUsize>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store, renders }
    }
}

impl Render for Probe {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.renders.fetch_add(1, Ordering::SeqCst);
        let state = self.store.read(cx).state();
        let tokens = theme(cx);
        div()
            .size_full()
            .bg(tokens.bg)
            .text_color(tokens.text)
            .child(
                div()
                    .id("search")
                    .role(Role::Button)
                    .aria_label(format!("Search {}", state.search)),
            )
    }
}

#[gpui::test]
fn store_changes_re_render_observing_views(cx: &mut TestAppContext) {
    let store = store();
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let renders = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&renders);
    let (_view, window) = cx.add_window_view(|_, cx| Probe::new(handle.clone(), counter, cx));
    window.run_until_parked();
    let before = renders.load(Ordering::SeqCst);

    store.update(|s| {
        s.search = "fix".to_owned();
        true
    });
    window.run_until_parked();
    assert!(renders.load(Ordering::SeqCst) > before);
    assert_eq!(
        handle.read_with(window, |h, _| h.state().search.clone()),
        "fix"
    );
}

#[gpui::test]
fn set_theme_replaces_the_global_tokens(cx: &mut TestAppContext) {
    cx.update(|cx| {
        assert_eq!(theme(cx).kind, ThemeKind::Dark);
        gitaverse_ui_theme::set_theme(cx, ThemeKind::HighContrast);
        assert_eq!(*theme(cx), Theme::HIGH_CONTRAST);
    });
}

/// Canary for the accessibility tests of rust-coding-standards.md §15.5: GPUI's test platform
/// (gpui-pre 0.3.9) never activates accessibility (its window has no `a11y_init`), so
/// `Window::debug_a11y_tree_json` is `None` in view tests and accessible names cannot be asserted
/// headless yet. When a GPUI upgrade makes this test fail, turn it into the assertion below and
/// add accessibility assertions to every view's tests.
#[gpui::test]
fn the_test_platform_does_not_record_the_accessibility_tree_yet(cx: &mut TestAppContext) {
    let store = store();
    store.update(|s| {
        s.search = "lanes".to_owned();
        true
    });
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let (_view, window) =
        cx.add_window_view(|_, cx| Probe::new(handle.clone(), Arc::new(AtomicUsize::new(0)), cx));
    window.run_until_parked();
    let tree = window.update(|window, _| window.debug_a11y_tree_json());
    // Once supported: `assert!(tree.unwrap().contains("Search lanes"))`.
    assert_eq!(tree, None);
}
