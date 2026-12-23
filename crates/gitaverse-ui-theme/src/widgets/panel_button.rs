//! The buttons that hide a panel around the graph (Rust addition). Each panel has one at its
//! own top right corner; the toolbar's buttons, which also show a hidden panel, use the same
//! icons.

use std::sync::Arc;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::panels::Panel;

use crate::icon::IconName;
use crate::metrics::icon;
use crate::theme::Theme;
use crate::widgets::button::IconButton;

/// The icon of `panel`; its filled form is an open panel, its outline a hidden one.
pub const fn panel_icon(panel: Panel) -> IconName {
    match panel {
        Panel::Left => IconName::PanelLeft,
        Panel::Bottom => IconName::PanelBottom,
        Panel::Right => IconName::PanelRight,
    }
}

/// The button inside an open `panel` that hides it.
pub fn hide_panel_button(store: &Arc<AppStore>, panel: Panel, t: &Theme) -> IconButton {
    let id = match panel {
        Panel::Left => "hide-left-panel",
        Panel::Bottom => "hide-bottom-pane",
        Panel::Right => "hide-right-panel",
    };
    let store = Arc::clone(store);
    IconButton::new(id, panel_icon(panel), panel.toggle_name(true))
        .title(panel.toggle_title(true))
        .shortcut(panel.aria_keys())
        .size(icon::DEFAULT)
        // As the toolbar's button: filled while the panel is open.
        .fill(true)
        .color(t.muted)
        .on_click(move |_, _, _| {
            store.toggle_panel(panel);
        })
}
