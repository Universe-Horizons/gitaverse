//! [`ArchitectureView`]: the view the window shows while a tab's Architecture is shown.

use gitaverse_ui_theme::StoreHandle;
use gpui::{Context, Entity, InteractiveElement, IntoElement, Render, Styled, Window, div};

/// The Architecture view of the active tab.
pub struct ArchitectureView {
    store: Entity<StoreHandle>,
}

impl ArchitectureView {
    /// The view over `store`; it renders again whenever the store changes.
    pub fn new(
        store: Entity<StoreHandle>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let _ = window;
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }
}

impl Render for ArchitectureView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let _state = self.store.read(cx).state();
        div()
            .id("architecture")
            .debug_selector(|| "architecture".to_owned())
            .size_full()
    }
}
