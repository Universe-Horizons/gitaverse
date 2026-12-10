//! The Architecture view on GPUI's headless test platform: it renders its element and follows
//! the store.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;
use gitaverse_ui_architecture::ArchitectureView;
use gitaverse_ui_model::{AppStore, StoreDeps, ThemeKind};
use gitaverse_ui_theme::StoreHandle;
use gpui::{AppContext as _, TestAppContext, px, size};

#[gpui::test]
fn the_view_renders_its_element_and_follows_the_store(cx: &mut TestAppContext) {
    let clock = FakeClock::starting_at(Duration::from_secs(1), Duration::ZERO);
    let ex = cx.executor();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: None,
        spawn: Arc::new(move |f| ex.spawn(f).detach()),
    });
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let (_view, window) =
        cx.add_window_view(move |window, cx| ArchitectureView::new(handle, window, cx));
    window.simulate_resize(size(px(1200.0), px(800.0)));
    window.run_until_parked();
    assert!(window.debug_bounds("architecture").is_some());
    store.update(|s| {
        s.reduce_motion = true;
        true
    });
    window.run_until_parked();
    assert!(window.debug_bounds("architecture").is_some());
}
