//! Window actions and their key bindings (rust-coding-standards.md §15.3).
//!
//! The keyboard map itself (which key does what in which state) is
//! `gitaverse_ui_model::handle_key`, which the window calls for every key press that reaches it
//! (TS `window.addEventListener('keydown')`). The actions here are the window-level commands the
//! map does not have: quitting (the Electron menu's Quit), and focusing the branch filter, which
//! `gitaverse-ui-panels` added for keyboard users.

use gpui::{App, KeyBinding, actions};

use crate::window::KEY_CONTEXT;

actions!(
    gitaverse,
    [
        /// Closes the window and quits once the core is disposed (TS `before-quit`).
        Quit,
        /// Focuses the filter of the left panel (Ctrl+Alt+F; Cmd+Alt+F on macOS), showing the panel if hidden.
        FocusFilter,
    ]
);

/// Binds the window's keys; run once at start-up.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-q", Quit, None),
        KeyBinding::new("secondary-alt-f", FocusFilter, Some(KEY_CONTEXT)),
    ]);
    // Tab and Shift+Tab stay inside dialogs, menus and the palette.
    gitaverse_ui_overlays::focus::bind_keys(cx);
}
