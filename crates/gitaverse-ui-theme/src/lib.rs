//! Gitaverse UI: the theme, fonts, icons and shared widgets of the GPUI desktop app.
//!
//! Port of `apps/desktop/src/styles/tokens.css` and `app.css` (as Rust theme values),
//! `components/Icon.tsx` (icons, avatars, status badges, path labels) and the primitives
//! several views share (rust-port-plan.md §2, wave 6; rust-coding-standards.md §15). Also the
//! GPUI side of the store: [`StoreHandle`], the counterpart of `src/state/context.tsx`, through
//! which every view observes `gitaverse_ui_model::AppStore`.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `src/styles/tokens.css` | [`Theme`] with [`Theme::DARK`], [`Theme::LIGHT`], [`Theme::HIGH_CONTRAST`]; [`theme`], [`set_theme`], GPUI Kit's theme mapped from it |
//! | `src/styles/app.css` (sizes) | [`metrics`]: type scale, radii, spacing, frame, layout clamps, controls, rows, overlays, scrollbar, focus ring |
//! | `src/styles/app.css` (component classes) | [`widgets`]: buttons, icon buttons, chips, segments, tabs, key hints, inputs, tooltips, scroll areas, split panes, menus, the context menu, toasts, the focus ring, progress bars, the starfield |
//! | `electron/repo/layout.ts` lane and author colours, `app.css` literal colours | [`palette`], [`css_color`] |
//! | `src/main.tsx` font imports (`@fontsource-variable/geist`, `geist-mono`) | [`fonts`]: the Geist TTFs embedded and registered |
//! | `src/components/Icon.tsx` (`Icon`, `Avatar`, `StatusBadge`, `PathLabel`) | [`icon`]: Material Symbols glyphs as embedded SVGs, [`Avatar`], [`StatusBadge`], [`path_label`] |
//! | `src/state/context.tsx` (`StoreProvider`, `useAppState`) | [`StoreHandle`] |
//!
//! [`init`] must run once at start-up, before any view renders.

pub mod fonts;
pub mod icon;
pub mod metrics;
pub mod palette;
mod store_handle;
mod theme;
pub mod widgets;

pub use crate::icon::{Assets, Avatar, Icon, IconName, StatusBadge, path_label};
pub use crate::palette::{css_color, lane_color};
pub use crate::store_handle::StoreHandle;
pub use crate::theme::{Shadow, Theme, theme};

use gitaverse_ui_model::ThemeKind;
use gpui::App;

/// Registers the fonts, GPUI Kit and the theme for `kind` (run once at start-up).
pub fn init(cx: &mut App, kind: ThemeKind) {
    fonts::register(cx);
    gpui_component::init(cx);
    set_theme(cx, kind);
}

/// Makes `kind` the window theme (the TS `data-theme` attribute): the Gitaverse tokens, and the
/// same colours, fonts and radii in GPUI Kit's theme so Kit widgets match; then refreshes every
/// window.
pub fn set_theme(cx: &mut App, kind: ThemeKind) {
    let tokens = Theme::for_kind(kind);
    cx.set_global(tokens);
    theme::kit::apply(cx, &tokens);
    cx.refresh_windows();
}
