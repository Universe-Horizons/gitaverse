//! Text inputs: GPUI Kit's `Input` styled as the prototype's `.field` and `.bare-input`, and the
//! `.filter-box` container around a bare input. Kit draws the caret, selection and placeholder
//! from the colours [`crate::set_theme`] maps onto its theme; the input entity
//! (`gpui_component::input::InputState`) belongs to the view.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Div, Entity, Focusable, IntoElement, ParentElement, SharedString, Styled, Window, div,
};
use gpui_component::input::{Input, InputState};

use crate::icon::{Icon, IconName};
use crate::metrics::{control, font, radius, space};
use crate::theme::Theme;
use crate::widgets::focus::focus_ring_shadows;

/// A boxed text field (`.field`): 34 px high, rounded, outlined on the surface colour, named
/// `label` for screen readers.
pub fn field(state: &Entity<InputState>, label: impl Into<SharedString>, theme: &Theme) -> Input {
    // `Styled::h`: Kit's own `Input::h` sizes only multi-line inputs.
    let input = Input::new(state).aria_label(label);
    Styled::h(input, control::FIELD_HEIGHT)
        .px(control::FIELD_PADDING)
        .rounded(radius::FIELD)
        .border_1()
        .border_color(theme.line2)
        .bg(theme.surface)
        .text_color(theme.text)
        .text_size(font::UI)
}

/// A borderless input that fills its container (`.bare-input`), for the filter and search
/// boxes and the palette.
///
/// While it has focus it draws the focus ring (TS `input:focus-visible { outline: 2px solid
/// var(--focus); outline-offset: 1px }`, which wins over `.bare-input { outline: 0 }`; a text
/// input matches `:focus-visible` however it got focus). Kit draws no focus state for an input
/// without appearance, so the ring is the theme's [`focus_ring_shadows`].
pub fn bare_input(
    state: &Entity<InputState>,
    label: impl Into<SharedString>,
    theme: &Theme,
    window: &Window,
    cx: &App,
) -> Input {
    let focused = input_focused(state, window, cx);
    let ring = focus_ring_shadows(theme);
    Input::new(state)
        .aria_label(label)
        .appearance(false)
        .flex_1()
        .min_w_0()
        .text_color(theme.text)
        .text_size(font::UI)
        .when(focused, |input| input.shadow(ring))
}

/// Whether the text input `state` (an `InputState` or `TextareaState`) has keyboard focus: the
/// ring of [`bare_input`], and of a borderless textarea through
/// [`focus_ring_shadows`](crate::widgets::focus_ring_shadows).
pub fn input_focused<T: Focusable>(state: &Entity<T>, window: &Window, cx: &App) -> bool {
    state.read(cx).focus_handle(cx).contains_focused(window, cx)
}

/// The filter box (`.filter-box`): a 30 px rounded row on the surface colour with a leading
/// icon; add the [`bare_input`] (and any trailing hint) as children.
pub fn filter_box(icon: IconName, theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(space::PX8)
        .h(control::FILTER_HEIGHT)
        .px(space::PX10)
        .rounded(radius::CONTROL)
        .bg(theme.surface)
        .border_1()
        .border_color(theme.line)
        .child(Icon::new(icon).color(theme.faint).into_any_element())
}
