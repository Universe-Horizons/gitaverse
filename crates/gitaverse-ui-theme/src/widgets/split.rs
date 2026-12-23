//! The three-column workspace (`.workspace` with `.side.left`, `.main`, `.side.right`): optional
//! side panels in the panel colour with a dividing line, around a main column that takes the
//! rest. A panel's width follows the window between two bounds (`App.tsx` `cols`) until someone
//! drags its divider (Rust addition).

use gpui::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    RenderOnce, Styled as _, Window, div, prelude::FluentBuilder as _,
};

use gitaverse_ui_model::panels::Panel;

use super::divider::{Divider, DividerState, Limits, Pane, end_drag, live_size, over_main};
use crate::metrics::layout;
use crate::theme::theme;

/// A row of an optional start panel, the main column and an optional end panel.
#[derive(IntoElement)]
pub struct SplitPane {
    id: ElementId,
    main: AnyElement,
    start: Option<Pane>,
    end: Option<Pane>,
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

    /// The start (left) panel.
    #[must_use]
    pub fn start(mut self, pane: Pane) -> Self {
        self.start = Some(pane);
        self
    }

    /// The end (right) panel.
    #[must_use]
    pub fn end(mut self, pane: Pane) -> Self {
        self.end = Some(pane);
        self
    }
}

/// A side panel's width before the window's room is counted, and its limits.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Wanted {
    width: Pixels,
    limits: Limits,
}

impl Wanted {
    fn new(panel: Panel, chosen: Option<Pixels>, window: Pixels) -> Self {
        let (auto, (min, max)) = match panel {
            Panel::Right => (layout::RIGHT_PANEL, layout::RIGHT_PANEL_LIMITS),
            Panel::Left | Panel::Bottom => (layout::LEFT_PANEL, layout::LEFT_PANEL_LIMITS),
        };
        let limits = Limits { min, max };
        Self {
            width: chosen.map_or_else(|| auto.resolve(window), |w| limits.clamp(w)),
            limits,
        }
    }

    /// Takes up to `over` from the width, not below the smallest one; returns the rest.
    fn give_way(&mut self, over: Pixels) -> Pixels {
        let given = over.min(self.width - self.limits.min).max(Pixels::ZERO);
        self.width -= given;
        over - given
    }
}

/// The widths of the start and the end panel in `room`, the window without the main column's
/// smallest width. Where both do not fit, the panel that was not resized last gives way first
/// (the start panel before any was), then the other one.
fn fit(room: Pixels, mut start: Wanted, mut end: Wanted, resized: Option<Panel>) -> [Pixels; 2] {
    let over = (start.width + end.width - room).max(Pixels::ZERO);
    let (first, then) = if resized == Some(Panel::Left) {
        (&mut end, &mut start)
    } else {
        (&mut start, &mut end)
    };
    let rest = first.give_way(over);
    then.give_way(rest);
    [start.width, end.width]
}

impl RenderOnce for SplitPane {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| DividerState::default());
        // The split is as wide as the window in every view that uses it.
        let total = window.viewport_size().width;
        let room = total - layout::GRAPH_MIN_WIDTH;
        let nothing = Wanted {
            width: Pixels::ZERO,
            limits: Limits {
                min: Pixels::ZERO,
                max: Pixels::ZERO,
            },
        };
        let wanted = |pane: Option<&Pane>| {
            pane.map_or(nothing, |p| {
                let chosen = live_size(&state, p.panel, cx).or(p.chosen);
                Wanted::new(p.panel, chosen, total)
            })
        };
        let (start, end) = (wanted(self.start.as_ref()), wanted(self.end.as_ref()));
        let [start_width, end_width] = fit(room, start, end, state.read(cx).resized);
        let divider = |pane: &Pane, width: Pixels, own: Wanted, other: Wanted| Divider {
            state: state.clone(),
            store: pane.store.clone(),
            panel: pane.panel,
            size: width,
            limits: Limits {
                min: own.limits.min,
                max: own
                    .limits
                    .max
                    .min(room - other.limits.min)
                    .max(own.limits.min),
            },
        };
        let side = |content: AnyElement, tab_group: Option<isize>, width: Pixels| {
            div()
                .when_some(tab_group, |d, index| {
                    d.tab_index(index).tab_group().tab_stop(false)
                })
                .relative()
                .flex()
                .flex_col()
                .flex_none()
                .min_h_0()
                .h_full()
                .w(width)
                .bg(t.panel)
                .border_color(t.line)
                .child(content)
        };
        // Where the grip begins, from the edge its panel is at.
        let beside = |panel: Panel, width: Pixels| width + over_main(panel) - layout::DIVIDER_GRIP;

        let mut row = end_drag(div().id(self.id), &state)
            .relative()
            .flex()
            .size_full()
            .min_h_0()
            .overflow_hidden();
        let mut grips = Vec::new();
        if let Some(pane) = self.start {
            let d = divider(&pane, start_width, start, end);
            row = d.follow(row).child(
                side(pane.content, pane.tab_group, start_width)
                    .border_r_1()
                    .debug_selector(|| "split-start".to_owned())
                    .child(d.line(cx)),
            );
            grips.push(d.grip(cx).left(beside(Panel::Left, start_width)));
        }
        row = row.child(
            div()
                .debug_selector(|| "split-main".to_owned())
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(self.main),
        );
        if let Some(pane) = self.end {
            let d = divider(&pane, end_width, end, start);
            row = d.follow(row).child(
                side(pane.content, pane.tab_group, end_width)
                    .border_l_1()
                    .debug_selector(|| "split-end".to_owned())
                    .child(d.line(cx)),
            );
            grips.push(d.grip(cx).right(beside(Panel::Right, end_width)));
        }
        row.children(grips)
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    fn wanted(panel: Panel, width: f32) -> Wanted {
        Wanted::new(panel, Some(px(width)), px(1512.0))
    }

    fn fitted(room: f32, left: f32, right: f32, resized: Option<Panel>) -> [f32; 2] {
        fit(
            px(room),
            wanted(Panel::Left, left),
            wanted(Panel::Right, right),
            resized,
        )
        .map(f32::from)
    }

    #[test]
    fn a_chosen_width_stays_within_the_limits() {
        assert_eq!(wanted(Panel::Left, 20.0).width, px(160.0));
        assert_eq!(wanted(Panel::Left, 900.0).width, px(480.0));
        assert_eq!(wanted(Panel::Right, 20.0).width, px(240.0));
        assert_eq!(wanted(Panel::Right, 900.0).width, px(640.0));
        let auto = Wanted::new(Panel::Left, None, px(1512.0));
        assert_eq!(auto.width, px(256.0), "the automatic width of today");
    }

    #[test]
    fn panels_with_room_keep_their_widths() {
        assert_eq!(fitted(1152.0, 300.0, 640.0, None), [300.0, 640.0]);
    }

    #[test]
    fn in_a_small_window_the_left_panel_gives_way_first_then_the_right_one() {
        assert_eq!(fitted(800.0, 300.0, 600.0, None), [200.0, 600.0]);
        assert_eq!(fitted(600.0, 300.0, 600.0, None), [160.0, 440.0]);
        assert_eq!(fitted(100.0, 300.0, 600.0, None), [160.0, 240.0]);
    }

    #[test]
    fn the_panel_resized_last_keeps_its_width() {
        assert_eq!(
            fitted(800.0, 400.0, 600.0, Some(Panel::Left)),
            [400.0, 400.0]
        );
        assert_eq!(
            fitted(800.0, 400.0, 600.0, Some(Panel::Right)),
            [200.0, 600.0]
        );
    }
}
