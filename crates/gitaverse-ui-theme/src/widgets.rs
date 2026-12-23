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
mod divider;
mod focus;
mod input;
mod measure;
mod menu;
mod panel_button;
mod progress;
mod scroll;
mod seg;
mod split;
mod stack;
mod starfield;
mod toast;
mod tooltip;

pub use self::a11y::{announced, heading, labelled, static_text};
pub use self::button::{Button, ButtonSize, ButtonVariant, ChipButton, ClickHandler, IconButton};
pub use self::divider::Pane;
pub use self::focus::{FocusRing, focus_ring_shadows};
pub use self::input::{bare_input, field, filter_box, input_focused};
pub use self::measure::MeasuredWidth;
pub use self::menu::{
    ContextMenu, MenuItem, RichMenuItem, context_menu_origin, menu, menu_separator, menu_title,
};
pub use self::panel_button::{hide_panel_button, panel_icon};
pub use self::progress::Progress;
pub use self::scroll::{scroll_area, scroll_area_x};
pub use self::seg::{Seg, SegButton, Tab, tab_list};
pub use self::split::SplitPane;
pub use self::stack::StackPane;
pub use self::starfield::{
    NEBULAE, Nebula, NebulaColor, NebulaGlow, STAR_TILE, STARS, Star, StarColor, Starfield,
    nebula_color, nebula_glow, star_color, stars_in,
};
pub use self::toast::{ToastCard, ToastKindStyle, ToastStack};
pub use self::tooltip::{
    DelayedShow, GRAPH_TIP_DELAY, TOOLTIP_DELAY, Tooltip, press_watch, tooltip,
};

use gpui::{
    Div, IntoElement, ParentElement, SharedString, Styled, div, prelude::FluentBuilder as _,
};

use crate::fonts;
use crate::metrics::{control, font, frame, radius, space};
use crate::theme::Theme;

/// A shortcut label as this platform writes it: the labels are written for Linux and Windows
/// (`Ctrl Shift P`); on macOS, where the keymap answers to Command as well as Control, the
/// leading modifiers become Apple's symbols in Apple's order (`⇧⌘P`). See [`key_label_for`].
pub fn key_label(label: &str) -> String {
    key_label_for(label, cfg!(target_os = "macos"))
}

/// [`key_label`] for an explicit platform: with `mac`, the leading `Ctrl`, `Shift` and `Alt`
/// words become `⌘`, `⇧` and `⌥` (ordered `⌥⇧⌘`), `Enter` becomes `↩`, and the rest follows with
/// no space (`Ctrl / shortcuts` is `⌘/ shortcuts`); otherwise the label is unchanged.
pub fn key_label_for(label: &str, mac: bool) -> String {
    if !mac {
        return label.to_owned();
    }
    let (mut alt, mut shift, mut cmd) = (false, false, false);
    let mut rest = label.trim_start();
    loop {
        let word = rest.split([' ', '+']).next().unwrap_or("");
        match word {
            "Ctrl" | "Cmd" => cmd = true,
            "Shift" => shift = true,
            "Alt" => alt = true,
            _ => break,
        }
        rest = rest[word.len()..].trim_start_matches([' ', '+']);
    }
    let mut out = String::new();
    for (on, symbol) in [(alt, '⌥'), (shift, '⇧'), (cmd, '⌘')] {
        if on {
            out.push(symbol);
        }
    }
    out.push_str(match rest {
        "Enter" => "↩",
        other => other,
    });
    out
}

/// A text naming shortcuts in parentheses (`Push (Ctrl+Shift+P)`, a tooltip or a placeholder)
/// as this platform writes them: on macOS each parenthesised shortcut goes through
/// [`key_label`] (`Push (⇧⌘P)`). See [`title_label_for`].
pub fn title_label(text: &str) -> String {
    title_label_for(text, cfg!(target_os = "macos"))
}

/// [`title_label`] for an explicit platform: a parenthesised part that starts with a modifier
/// word (`Ctrl`, `Shift`, `Alt`) followed by `+` or a space is a shortcut; the rest is kept.
pub fn title_label_for(text: &str, mac: bool) -> String {
    let is_shortcut = |s: &str| {
        ["Ctrl", "Shift", "Alt"]
            .iter()
            .any(|m| s.strip_prefix(m).is_some_and(|r| r.starts_with(['+', ' '])))
    };
    if !mac {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('(') {
        let (before, after) = rest.split_at(open + 1);
        out.push_str(before);
        rest = after;
        if let Some(close) = after.find(')')
            && is_shortcut(&after[..close])
        {
            out.push_str(&key_label_for(&after[..close], true));
            rest = &after[close..];
        }
    }
    out.push_str(rest);
    out
}

/// A key hint (`.kbd`): `Ctrl+P` in small mono text inside a rounded outline, written for this
/// platform ([`key_label`]).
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
        .child(key_label(&keys.into()))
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

#[cfg(test)]
mod key_label_tests {
    use super::{key_label_for, title_label_for};

    #[test]
    fn mac_labels_use_apples_symbols_in_apples_order() {
        let mac = |l| key_label_for(l, true);
        assert_eq!(mac("Ctrl P"), "⌘P");
        assert_eq!(mac("Ctrl 1"), "⌘1");
        assert_eq!(mac("Ctrl Shift P"), "⇧⌘P");
        assert_eq!(mac("Ctrl+Alt+F"), "⌥⌘F");
        assert_eq!(mac("Ctrl Shift Enter"), "⇧⌘↩");
        assert_eq!(mac("Ctrl ↵"), "⌘↵");
        assert_eq!(mac("Ctrl / shortcuts"), "⌘/ shortcuts");
        assert_eq!(mac("Esc"), "Esc");
        assert_eq!(mac("Shift"), "⇧");
    }

    #[test]
    fn other_platforms_keep_the_label() {
        assert_eq!(key_label_for("Ctrl Shift P", false), "Ctrl Shift P");
        assert_eq!(
            title_label_for("Push (Ctrl+Shift+P)", false),
            "Push (Ctrl+Shift+P)"
        );
    }

    #[test]
    fn mac_titles_rewrite_only_their_parenthesised_shortcuts() {
        let mac = |l| title_label_for(l, true);
        assert_eq!(mac("Push (Ctrl+Shift+P)"), "Push (⇧⌘P)");
        assert_eq!(mac("Zoom out (Ctrl+-)"), "Zoom out (⌘-)");
        assert_eq!(mac("Open in terminal (Ctrl+`)"), "Open in terminal (⌘`)");
        assert_eq!(mac("Filter  (Ctrl+Alt+F)"), "Filter  (⌥⌘F)");
        assert_eq!(
            mac("Undo: stage a (1).ts (Ctrl+Z)"),
            "Undo: stage a (1).ts (⌘Z)"
        );
        assert_eq!(mac("Zoom in (⌘ scroll)"), "Zoom in (⌘ scroll)");
        assert_eq!(
            mac("Filters (Controls) (unclosed"),
            "Filters (Controls) (unclosed"
        );
    }
}
