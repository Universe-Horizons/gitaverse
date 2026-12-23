//! The graph above the bottom pane (`.main` with `.graph-area { max-height: 62% }`): the graph
//! is as tall as its rows up to a share of the column and the pane takes the rest, until
//! someone drags the divider between them (Rust addition). Without a pane the graph takes the
//! whole column.

use gpui::{
    AnyElement, App, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, RenderOnce, Styled as _, Window, canvas, div, prelude::FluentBuilder as _, relative,
};

use super::divider::{BORDER, Divider, DividerState, Limits, Pane, end_drag, live_size, over_main};
use crate::metrics::{frame, layout};
use crate::theme::theme;

/// The heights measured in the last frame, for the rules CSS cannot say.
#[derive(Default)]
struct Measured {
    /// The whole column.
    column: Option<Pixels>,
    /// The pane, while its height is the automatic one.
    pane: Option<Pixels>,
}

/// A column of the graph and, below it, an optional pane.
#[derive(IntoElement)]
pub struct StackPane {
    id: ElementId,
    main: AnyElement,
    main_min: Pixels,
    below: Option<Pane>,
}

impl StackPane {
    /// The graph alone; a pane below it leaves it at least `main_min`. The graph's view has to
    /// grow and shrink with the room it gets.
    pub fn new(id: impl Into<ElementId>, main: impl IntoElement, main_min: Pixels) -> Self {
        Self {
            id: id.into(),
            main: main.into_any_element(),
            main_min,
            below: None,
        }
    }

    /// The pane below.
    #[must_use]
    pub fn below(mut self, pane: Pane) -> Self {
        self.below = Some(pane);
        self
    }
}

/// The sizes the pane can have in a column of `column`: it leaves the graph `main_min`, unless
/// the column is too low for both.
fn pane_limits(column: Pixels, main_min: Pixels) -> Limits {
    let min = layout::BOTTOM_PANE_MIN;
    Limits {
        min,
        max: (column - main_min).max(min),
    }
}

/// The most the graph takes over a pane of automatic height in a column of `column`: its share,
/// or less so that the pane gets `pane_min`, but never less than `main_min`.
fn graph_max(column: Pixels, main_min: Pixels, pane_min: Pixels) -> Pixels {
    let share = frame::PANE_HEAD + column * layout::GRAPH_MAX_HEIGHT;
    share.min((column - pane_min).max(main_min))
}

/// Reports a height once it changed. The layout uses it from the next frame on, so the view
/// asks for one.
fn measure(
    measured: Entity<Measured>,
    slot: fn(&mut Measured) -> &mut Option<Pixels>,
) -> impl IntoElement {
    canvas(
        move |bounds, _, cx| {
            let height = bounds.size.height;
            let changed = measured.update(cx, |m, _| slot(m).replace(height) != Some(height));
            if changed {
                cx.defer(move |cx| measured.update(cx, |_, cx| cx.notify()));
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

impl RenderOnce for StackPane {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let state = window.use_keyed_state((self.id.clone(), "drag"), cx, |_, _| {
            DividerState::default()
        });
        let measured =
            window.use_keyed_state((self.id.clone(), "size"), cx, |_, _| Measured::default());
        let (column, auto) = {
            let m = measured.read(cx);
            (m.column, m.pane)
        };
        let name = self.id.to_string();
        let stack = end_drag(div().id(self.id), &state)
            .debug_selector(move || name)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(measure(measured.clone(), |m| &mut m.column));
        let main = div()
            .debug_selector(|| "stack-main".to_owned())
            .flex()
            .flex_col()
            .w_full()
            .min_h_0();
        let Some(pane) = self.below else {
            return stack.child(main.flex_1().child(self.main));
        };
        let limits = pane_limits(column.unwrap_or(Pixels::MAX), self.main_min);
        let chosen = live_size(&state, pane.panel, cx)
            .or(pane.chosen)
            .map(|height| limits.clamp(height));
        let divider = Divider {
            state: state.clone(),
            store: pane.store.clone(),
            panel: pane.panel,
            // The measured height is without the line.
            size: chosen
                .or(auto.map(|height| height + BORDER))
                .unwrap_or(limits.min),
            limits,
        };
        let main = if chosen.is_some() {
            main.flex_1()
        } else {
            // The graph's header is not part of its share of the column.
            main.flex_none().map(|d| match column {
                Some(column) => d.max_h(graph_max(column, self.main_min, pane.auto_min)),
                None => d.max_h(relative(layout::GRAPH_MAX_HEIGHT)),
            })
        };
        let below = div()
            .debug_selector(|| "stack-below".to_owned())
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .min_h_0()
            .border_t_1()
            .border_color(t.line)
            .map(|d| match chosen {
                Some(height) => d.flex_none().h(height),
                None => d
                    .flex_1()
                    .child(measure(measured, |m| &mut m.pane)),
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(pane.content),
            )
            .child(divider.line(cx))
            // From the inside of the pane's border.
            .child(divider.grip(cx).top(-(over_main(pane.panel) + BORDER)));
        divider
            .follow(stack)
            .child(main.child(self.main))
            .child(below)
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    #[test]
    fn the_pane_leaves_the_graph_its_smallest_height() {
        let limits = pane_limits(px(700.0), px(180.0));
        assert_eq!((limits.min, limits.max), (px(120.0), px(520.0)));
        assert_eq!(limits.clamp(px(600.0)), px(520.0));
        assert_eq!(limits.clamp(px(10.0)), px(120.0));
    }

    #[test]
    fn a_pane_that_needs_more_room_takes_it_from_the_graph() {
        let share = |column: Pixels| frame::PANE_HEAD + column * layout::GRAPH_MAX_HEIGHT;
        let graph = |column, pane| graph_max(px(column), px(180.0), px(pane));
        // There is room for both, then the graph gives way, down to its least height.
        assert_eq!(graph(900.0, 260.0), share(px(900.0)));
        assert_eq!(graph(500.0, 120.0), share(px(500.0)));
        assert_eq!(graph(500.0, 260.0), px(240.0));
        assert_eq!(graph(400.0, 260.0), px(180.0));
    }

    #[test]
    fn a_column_too_low_for_both_keeps_the_panes_smallest_height() {
        let limits = pane_limits(px(250.0), px(180.0));
        assert_eq!(limits.clamp(px(600.0)), px(120.0));
    }
}
