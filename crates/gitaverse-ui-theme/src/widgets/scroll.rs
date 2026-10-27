//! Scroll containers with the prototype's thin scrollbars (`::-webkit-scrollbar`: a rounded
//! `--line2` thumb on a transparent track). GPUI Kit draws the scrollbar from the colours
//! [`crate::set_theme`] maps (`scrollbar_thumb` is `--line2`).

use gpui::{Div, ElementId, InteractiveElement as _, Stateful, Styled, div};
use gpui_component::scroll::{Scrollable, ScrollableElement as _};

/// A vertically scrolling column (`overflow: auto` of `.rp-scroll`, the left panel tree, the
/// palette list) with a scrollbar.
#[track_caller]
pub fn scroll_area(id: impl Into<ElementId>) -> Scrollable<Stateful<Div>> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .min_h_0()
        .overflow_y_scrollbar()
}

/// A horizontally scrolling row (`overflow-x: auto`, the graph canvas) with a scrollbar.
#[track_caller]
pub fn scroll_area_x(id: impl Into<ElementId>) -> Scrollable<Stateful<Div>> {
    div().id(id).flex().min_w_0().overflow_x_scrollbar()
}
