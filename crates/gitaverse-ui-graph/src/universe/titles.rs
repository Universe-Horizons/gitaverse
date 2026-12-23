//! The line of titles over the rows: Time, Summary, Branches and Changes. Over every lane that
//! comes from above the view it has a small mark in the lane's colour: the mark names the branch,
//! whose own name has scrolled away, and goes to its newest commit.

use gitaverse_ui_theme::Theme;
use gitaverse_ui_theme::metrics::{font, space};
use gitaverse_ui_theme::widgets::tooltip;
use gpui::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, px,
};

use super::{LaneSpot, Universe};
use crate::metrics::rows as rm;
use crate::paint::pxf;
use crate::plan::{FramePlan, MarkPlan};

/// The room the word "Branches" takes.
const BRANCHES_WIDTH: f64 = 52.0;

/// The line of titles.
pub(crate) fn titles(
    view: &Universe,
    plan: &FramePlan,
    t: &Theme,
    cx: &Context<'_, Universe>,
) -> AnyElement {
    let layout = &plan.layout;
    let title = |x: f64, width: f64, text: &'static str| {
        div()
            .absolute()
            .left(pxf(x))
            .top_0()
            .w(pxf(width))
            .h_full()
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .child(text)
    };
    let lanes = layout.lanes;
    // One or two lanes are narrower than the word: it then starts further left.
    let right = plan.view.width - f64::from(f32::from(space::PX16));
    let branches_end = layout.changes.map_or(right, |c| c.x + c.width / 3.0);
    let branches = lanes.x.min(branches_end - BRANCHES_WIDTH);
    let marks = plan.marks.iter().map(|m| mark(view, m, cx));
    div()
        .id("graph-titles")
        .debug_selector(|| "graph-titles".to_owned())
        .relative()
        .flex_none()
        .w_full()
        .h(rm::TITLES)
        .bg(t.panel)
        .border_b_1()
        .border_color(t.line)
        .overflow_hidden()
        .text_size(font::LABEL)
        .text_color(t.muted)
        .children(layout.time.map(|c| title(c.x, c.width, "Time")))
        .child(title(layout.text.x, layout.text.width, "Summary"))
        .child(title(branches, branches_end - branches, "Branches"))
        .children(
            layout
                .changes
                .map(|c| title(c.x, c.width, "Changes").justify_end()),
        )
        .children(marks)
        .into_any_element()
}

/// The mark of a lane whose names are above the view.
fn mark(view: &Universe, m: &MarkPlan, cx: &Context<'_, Universe>) -> AnyElement {
    let app = view.app(cx);
    let newest = m.newest.clone();
    // A line of a merge has a column beside the one of its branch.
    let selector = format!("lane-mark-{}-{}", m.lane, m.column);
    let id = format!("{selector}-{}", newest.as_deref().unwrap_or("wip"));
    let spot = LaneSpot::Mark {
        lane: m.lane,
        column: m.column,
    };
    div()
        .id(ElementId::Name(id.into()))
        .debug_selector(move || selector)
        .role(Role::Button)
        .aria_label(format!("Go to the newest commit of {}", m.title))
        .tooltip(tooltip(format!(
            "{}\nClick: go to its newest commit",
            m.title
        )))
        .absolute()
        .bottom_0()
        .left(pxf(m.x) - rm::MARK_TARGET / 2.0)
        .w(rm::MARK_TARGET)
        .h(rm::MARK_TARGET)
        .flex()
        .items_end()
        .justify_center()
        .cursor_pointer()
        .child(
            div()
                .w(rm::MARK_TARGET - px(2.0))
                .h(rm::MARK)
                .rounded_t(rm::MARK)
                .bg(m.color),
        )
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            this.on_lane_hover(spot, *hovered, cx);
        }))
        .on_click(move |_, _, _| match &newest {
            Some(id) => app.go_to_commit(id),
            None => app.select_wip(),
        })
        .into_any_element()
}
