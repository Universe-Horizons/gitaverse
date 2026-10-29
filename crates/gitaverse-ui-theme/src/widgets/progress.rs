//! Progress bars (`.progress`, `.progress.indeterminate`): a 4 px rounded track in the line
//! colour with an accent bar, either a share of the width or, for operations of unknown length,
//! a 35 % bar sliding across every 1.2 s (`@keyframes gaSlide`).

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, App, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, ease_in_out, prelude::FluentBuilder as _, relative,
};

use crate::metrics::radius;
use crate::theme::theme;

/// How long one slide of the indeterminate bar takes.
pub(crate) const SLIDE: Duration = Duration::from_millis(1200);
/// The width of the indeterminate bar (TS `width: '35%'`).
pub(crate) const SLIDE_WIDTH: f32 = 0.35;

/// A progress bar of a given width: `Some(pct)` (0 to 100) or `None` for unknown progress.
#[derive(IntoElement, Debug, Clone)]
pub struct Progress {
    id: ElementId,
    percent: Option<f32>,
    /// `None`: the width of its container.
    width: Option<Pixels>,
    height: Pixels,
    label: Option<SharedString>,
}

impl Progress {
    /// A bar `width` wide showing `percent` (`None`: indeterminate).
    pub fn new(id: impl Into<ElementId>, percent: Option<f32>, width: Pixels) -> Self {
        Self {
            id: id.into(),
            percent,
            width: Some(width),
            height: crate::metrics::space::PX4,
            label: None,
        }
    }

    /// A bar as wide as its container.
    pub fn fill(id: impl Into<ElementId>, percent: Option<f32>) -> Self {
        Self {
            width: None,
            ..Self::new(id, percent, Pixels::ZERO)
        }
    }

    /// The accessible name (what is in progress), when no visible text next to the bar says
    /// it.
    #[must_use]
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// The bar height (4 px; the rebase dialog uses 5).
    #[must_use]
    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }
}

/// Where the sliding bar's left edge is at `delta` (0 to 1) of a slide, as a share of the
/// track: `translateX(-100%)` to `translateX(290%)` of a 35 % bar.
pub(crate) fn slide_offset(delta: f32) -> f32 {
    SLIDE_WIDTH * (-1.0 + 3.9 * delta)
}

impl RenderOnce for Progress {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let track = div()
            .id(self.id.clone())
            .role(Role::ProgressIndicator)
            .when_some(self.label, StatefulInteractiveElement::aria_label)
            .relative()
            .map(|d| match self.width {
                Some(width) => d.w(width),
                None => d.w_full(),
            })
            .h(self.height)
            .rounded(radius::HAIRLINE)
            .bg(t.line)
            .overflow_hidden();
        match self.percent {
            Some(pct) => {
                let share = (pct / 100.0).clamp(0.0, 1.0);
                track
                    .aria_numeric_value(f64::from(share * 100.0))
                    .aria_min_numeric_value(0.0)
                    .aria_max_numeric_value(100.0)
                    .child(div().h_full().w(relative(share)).bg(t.accent))
                    .into_any_element()
            }
            None => track
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .h_full()
                        .w(relative(SLIDE_WIDTH))
                        .bg(t.accent)
                        .with_animation(
                            self.id,
                            Animation::new(SLIDE).repeat().with_easing(ease_in_out),
                            |bar, delta| bar.left(relative(slide_offset(delta))),
                        ),
                )
                .into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_indeterminate_bar_slides_from_outside_left_to_outside_right() {
        assert!((slide_offset(0.0) + 0.35).abs() < 1e-6);
        // translateX(290%) of a 35 % bar puts its left edge at 101.5 %.
        assert!((slide_offset(1.0) - 1.015).abs() < 1e-6);
    }
}
