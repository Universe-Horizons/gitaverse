//! The three-column workspace (`.workspace` with `.side.left`, `.main`, `.side.right`): optional
//! side panels whose widths follow the window between two bounds (`App.tsx` `cols`), in the
//! panel colour with a dividing line, around a main column that takes the rest.

use gpui::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, Styled, Window, div, prelude::FluentBuilder as _,
};

use crate::metrics::Clamp;
use crate::theme::theme;

/// A side panel: its content and width rule.
struct Side {
    content: AnyElement,
    width: Clamp,
}

/// A row of an optional start panel, the main column and an optional end panel.
#[derive(IntoElement)]
pub struct SplitPane {
    id: ElementId,
    main: AnyElement,
    start: Option<Side>,
    end: Option<Side>,
}

impl SplitPane {
    /// The main column alone.
    pub fn new(id: impl Into<ElementId>, main: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            main: main.into_any_element(),
            start: None,
            end: None,
        }
    }

    /// The start (left) panel, `width` wide (`metrics::layout::LEFT_PANEL`).
    #[must_use]
    pub fn start(mut self, content: impl IntoElement, width: Clamp) -> Self {
        self.start = Some(Side {
            content: content.into_any_element(),
            width,
        });
        self
    }

    /// The end (right) panel, `width` wide (`metrics::layout::RIGHT_PANEL`).
    #[must_use]
    pub fn end(mut self, content: impl IntoElement, width: Clamp) -> Self {
        self.end = Some(Side {
            content: content.into_any_element(),
            width,
        });
        self
    }
}

impl RenderOnce for SplitPane {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let viewport = window.viewport_size().width;
        let side = |side: Side| {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .min_h_0()
                .h_full()
                .w(side.width.resolve(viewport))
                .bg(t.panel)
                .border_color(t.line)
                .child(side.content)
        };
        div()
            .id(self.id)
            .flex()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .when_some(self.start, |d, start| {
                d.child(
                    side(start)
                        .border_r_1()
                        .debug_selector(|| "split-start".to_owned()),
                )
            })
            .child(
                div()
                    .debug_selector(|| "split-main".to_owned())
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(self.main),
            )
            .when_some(self.end, |d, end| {
                d.child(
                    side(end)
                        .border_l_1()
                        .debug_selector(|| "split-end".to_owned()),
                )
            })
    }
}
