//! The primitives two or more view crates share, styled from the theme (the component classes
//! of `app.css`): buttons and icon buttons, segmented toggles and tabs, key hints, inputs,
//! tooltips with a delay, scroll areas, split panes, menus and the context-menu container, the
//! toast stack, the focus ring, progress bars and the starfield background.
//!
//! Every interactive widget takes a stable element id, exposes a role and an accessible name
//! and is reachable with the keyboard (rust-coding-standards.md §15.5): buttons are tab stops
//! that Enter and Space activate, and show the focus ring when focused from the keyboard.

mod a11y;
mod button;
mod focus;
mod input;
mod menu;
mod progress;
mod scroll;
mod seg;
mod split;
mod starfield;
mod toast;
mod tooltip;

pub use self::a11y::{announced, heading, labelled, static_text};
pub use self::button::{Button, ButtonSize, ButtonVariant, ChipButton, ClickHandler, IconButton};
pub use self::focus::{FocusRing, focus_ring_shadows};
pub use self::input::{bare_input, field, filter_box, input_focused};
pub use self::menu::{
    ContextMenu, MenuItem, RichMenuItem, context_menu_origin, menu, menu_separator, menu_title,
};
pub use self::progress::Progress;
pub use self::scroll::{scroll_area, scroll_area_x};
pub use self::seg::{Seg, SegButton, Tab, tab_list};
pub use self::split::SplitPane;
pub use self::starfield::{
    NEBULAE, Nebula, NebulaColor, NebulaGlow, STAR_TILE, STARS, Star, StarColor, Starfield,
    nebula_color, nebula_glow, star_color, stars_in,
};
pub use self::toast::{ToastCard, ToastKindStyle, ToastStack};
pub use self::tooltip::{DelayedShow, GRAPH_TIP_DELAY, TOOLTIP_DELAY, Tooltip, tooltip};

use gpui::{
    Div, IntoElement, ParentElement, SharedString, Styled, div, prelude::FluentBuilder as _,
};

use crate::fonts;
use crate::metrics::{control, font, frame, radius, space};
use crate::theme::Theme;

/// A key hint (`.kbd`): `Ctrl+P` in small mono text inside a rounded outline.
pub fn kbd(keys: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .flex_none()
        .px(control::KBD_PADDING_X)
        .py(control::KBD_PADDING_Y)
        .rounded(radius::SM)
        .border_1()
        .border_color(theme.line2)
        .text_color(theme.muted)
        .font_family(fonts::MONO)
        .font_weight(font::MEDIUM)
        .text_size(font::CAPTION)
        .whitespace_nowrap()
        .child(keys.into())
}

/// A small upper-case section label (`.eyebrow`). GPUI has no `text-transform`, so the text is
/// upper-cased here.
pub fn eyebrow(text: &str, theme: &Theme) -> Div {
    div()
        .text_size(font::LABEL)
        .font_weight(font::SEMIBOLD)
        .text_color(theme.muted)
        .child(text.to_uppercase())
}

/// An [`eyebrow`] that screen readers find as a section heading (level 3) named by its text
/// as written (not upper-cased).
pub fn eyebrow_heading(
    id: impl Into<gpui::ElementId>,
    text: &str,
    theme: &Theme,
) -> gpui::Stateful<Div> {
    heading(id, text.to_owned(), 3).child(eyebrow(text, theme))
}

/// A pane header (`.pane-head`): a 40 px bar in the panel colour with a bottom border, its
/// children in a row.
pub fn pane_head(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::PX10)
        .h(frame::PANE_HEAD)
        .px(space::PX12)
        .border_b_1()
        .border_color(theme.line)
        .bg(theme.panel)
        .whitespace_nowrap()
        .overflow_hidden()
        .min_w_0()
}

/// A card (`.card`): a bordered, rounded column on the surface colour.
pub fn card(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(space::PX10)
        .p(space::PX12)
        .rounded(radius::MENU)
        .border_1()
        .border_color(theme.line2)
        .bg(theme.surface)
}

/// A centred placeholder (`.empty-state`): muted text in the middle of the remaining space.
pub fn empty_state(theme: &Theme) -> Div {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(space::PX8)
        .p(space::PX24)
        .text_color(theme.muted)
        .text_size(font::BODY)
        .text_center()
}

/// A labelled divider of the toolbar (`.tb-sep`): 1 × 20 px in the line colour.
pub fn separator_vertical(theme: &Theme) -> Div {
    div()
        .flex_none()
        .w(space::PX1)
        .h(frame::TOOLBAR_SEPARATOR)
        .mx(space::PX6)
        .bg(theme.line)
}

/// One line that ends with an ellipsis when it does not fit (`.ellipsis`).
pub fn ellipsis(child: impl IntoElement) -> Div {
    div().min_w_0().overflow_hidden().truncate().child(child)
}

/// Text in the mono family (`.mono`), optionally in a token colour.
pub fn mono(text: impl Into<SharedString>, color: Option<gpui::Rgba>) -> Div {
    div()
        .font_family(fonts::MONO)
        .when_some(color, Styled::text_color)
        .child(text.into())
}
