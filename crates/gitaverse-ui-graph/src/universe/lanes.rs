//! The lane column of the Universe (TS `.lane-col` of `Universe.tsx`), the "Branches" bar: one
//! row per visible lane with its colour bar, a kind icon (or the HEAD pill), the name, the
//! second line, PR and conflict pills. Rows of branches are drag sources and drop targets
//! (rows of merged history or of branches without a lane are neither): dropping one lane on
//! another opens the drop menu (merge, rebase, interactive rebase, pull request), which
//! `gitaverse-ui-overlays` shows from `AppState::drop`.
//!
//! Rust additions: the bar is a list for screen readers ("Branch lanes", each row a list item
//! with its place, the selected lane marked selected); the selected lane keeps a highlighted
//! row; the tooltip shows the full name (every branch of a shared row); a click or Enter goes
//! to the lane's newest commit, showing the lane again if it was hidden.

use std::rc::Rc;
use std::sync::Arc;

use crate::metrics::canvas::LANE_COLUMN_SHARE;
use gitaverse_ui_model::demo::lane as demo_lane;
use gitaverse_ui_model::graph::{
    ahead_behind_label, lane_description, lane_tooltip, selected_lane,
};
use gitaverse_ui_model::keyboard::ACTIVATES_ON_ENTER;
use gitaverse_ui_model::{
    AppState, AppStore, ContextMenu, DropMenu, Lane, LaneKind, RightPanelMode,
};
use gitaverse_ui_theme::metrics::{control, font, frame, layout, radius, space};
use gitaverse_ui_theme::widgets::{FocusRing as _, tooltip};
use gitaverse_ui_theme::{Icon, IconName, Theme, fonts, palette, theme};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, DragMoveEvent, ElementId, FontWeight, HighlightStyle,
    Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _,
    Render, Rgba, Role, ScrollWheelEvent, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledText, Window, div, point, px,
};

use super::{Universe, lane_rgba};
use crate::metrics::{lane, pill};
use crate::paint::pxf;
use crate::plan::GraphMetrics;

/// What a dragged lane carries (TS `dataTransfer` `text/plain` with the lane index, and
/// `dragSrc`).
#[derive(Debug, Clone, PartialEq)]
pub struct LaneDrag {
    /// The dragged lane.
    pub lane: usize,
    name: SharedString,
    color: Rgba,
}

/// The pill that follows the pointer while a lane is dragged (TS: the browser's drag image).
struct LaneDragPreview {
    name: SharedString,
    color: Rgba,
}

impl Render for LaneDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let t = *theme(cx);
        div()
            .flex()
            .items_center()
            .gap(space::PX6)
            .h(lane::PREVIEW_HEIGHT)
            .px(space::PX8)
            .rounded(radius::ROW)
            .border_1()
            .border_color(t.line2)
            .bg(t.raised)
            .shadow(t.shadow())
            .text_size(font::UI)
            .font_weight(font::SEMIBOLD)
            .text_color(t.text)
            .child(
                div()
                    .w(lane::BAR_WIDTH)
                    .h(lane::PREVIEW_BAR_HEIGHT)
                    .rounded(lane::BAR_RADIUS)
                    .bg(self.color),
            )
            .child(self.name.clone())
    }
}

/// The name of a lane with its folder prefix in `--faint` (TS: the two spans of the row). A
/// shared row's summary (`a, b +2`) is not one branch, so it is drawn plain.
fn lane_name(lane: &Lane, t: &Theme) -> StyledText {
    let name = lane.name.as_str();
    let split = if lane.names.len() > 1 {
        0
    } else {
        name.rfind('/').map_or(0, |i| i + 1)
    };
    let mut highlights = Vec::new();
    if split > 0 {
        highlights.push((
            0..split,
            HighlightStyle {
                color: Some(Hsla::from(t.faint)),
                font_weight: Some(FontWeight::NORMAL),
                ..HighlightStyle::default()
            },
        ));
    }
    StyledText::new(name.to_owned()).with_highlights(highlights)
}

/// The icon of a lane row's kind: a local branch, a remote-only branch, merged history (a tag
/// keeps it: a tag), branches without a lane of their own, or detached HEAD.
pub(crate) fn lane_icon(lane: &Lane) -> IconName {
    match lane.kind {
        Some(LaneKind::Remote) => IconName::Cloud,
        Some(LaneKind::Detached) => IconName::MyLocation,
        Some(LaneKind::Overflow) => IconName::MoreHoriz,
        Some(LaneKind::Merged)
            if lane
                .note
                .as_deref()
                .is_some_and(|n| n.starts_with("tagged")) =>
        {
            IconName::Sell
        }
        Some(LaneKind::Merged) => IconName::CallMerge,
        Some(LaneKind::Local) | None => IconName::ForkRight,
    }
}

/// Whether a lane row can be dragged onto another (a branch; not merged history nor a row
/// of branches without a lane).
fn draggable(lane: &Lane) -> bool {
    !matches!(lane.kind, Some(LaneKind::Merged | LaneKind::Overflow))
}

/// The lane under a moving lane drag (TS `onDragOver`/`onDragLeave`).
fn drag_over(app: &AppStore, li: usize, ev: &DragMoveEvent<LaneDrag>, src: usize) {
    let inside = ev.bounds.contains(&ev.event.position);
    let cur = app.state().drag_over;
    let next = if inside && src != li {
        Some(li)
    } else if cur == Some(li) {
        None
    } else {
        cur
    };
    if next != cur {
        app.update(|s| {
            s.drag_over = next;
            true
        });
    }
}

/// The lane column.
pub(crate) fn lane_column(
    view: &Universe,
    s: &AppState,
    m: &GraphMetrics,
    narrow: bool,
    window: &Window,
    t: &Theme,
    cx: &mut Context<'_, Universe>,
) -> AnyElement {
    let app = view.app(cx);
    let scroll_y = pxf(view.scroll_y);
    let width = layout::LANE_COLUMN
        .resolve(window.viewport_size().width)
        .min(view.width.get() * LANE_COLUMN_SHARE)
        .max(layout::LANE_COLUMN.min);
    let hl = s.hover_lane;
    let head_lane = if s.rebase.is_some() {
        demo_lane::CRLF
    } else {
        s.head
    };

    let axis = div()
        .absolute()
        .left_0()
        .right_0()
        .top(-scroll_y)
        .h(frame::AXIS_HEAD)
        .flex()
        .items_center()
        .px(space::PX12)
        .text_size(font::LABEL)
        .text_color(t.faint)
        .border_b_1()
        .border_color(t.line)
        .whitespace_nowrap()
        .overflow_hidden()
        .when(!narrow, |d| d.child("Branches"));

    let selected = selected_lane(s);
    let count = m.vis.len();
    let rows = m.vis.iter().enumerate().filter_map(|(k, &li)| {
        let lane = s.lanes.get(li)?;
        let color = lane_rgba(s, li, t);
        let is_head = li == head_lane;
        let is_selected = selected == Some(li);
        let can_drag = draggable(lane);
        let drop_target = s.drag_over == Some(li);
        let selector = super::lane_row_selector(k);
        let drag = LaneDrag {
            lane: li,
            name: lane.name.clone().into(),
            color,
        };
        let (hover_app, click_app, menu_app, move_app, drop_app, key_app) = (
            Arc::clone(&app),
            Arc::clone(&app),
            Arc::clone(&app),
            Arc::clone(&app),
            Arc::clone(&app),
            Arc::clone(&app),
        );
        let bounds = Rc::clone(&view.canvas_bounds);
        let row_top = pxf(m.row_top(k)) - scroll_y;
        let lh = m.g.lh;
        let description = lane_description(lane, is_head);

        let pr_pill = lane.pr.map(|pr| {
            let set = Arc::clone(&app);
            div()
                .id(ElementId::Name(format!("pr-{}", lane.name).into()))
                .debug_selector(move || format!("pr-{pr}"))
                .role(Role::Button)
                .aria_label(format!("Pull request #{pr}"))
                .tooltip(tooltip(format!("Pull request #{pr}")))
                .flex()
                .items_center()
                .gap(pill::GAP)
                .h(lane::META_LINE)
                .px(pill::PADDING_X)
                .rounded(radius::XS)
                .border_1()
                .border_color(t.line2)
                .text_color(t.text)
                .cursor_pointer()
                .tab_index(0)
                .focus_ring(t)
                .child(
                    Icon::new(IconName::CallMerge)
                        .size(pill::PR_ICON)
                        .color(t.text),
                )
                .child(format!("#{pr}"))
                .child(div().size(pill::PR_DOT).rounded_full().bg(if pr == 42 {
                    t.del
                } else {
                    t.add
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    set.update(|s| {
                        s.rp = RightPanelMode::PullRequest;
                        s.right_open = true;
                        true
                    });
                })
        });

        let conflict_pill = (lane.conflict.is_some() && s.rebase.is_none()).then(|| {
            let run = Arc::clone(&app);
            div()
                .id(ElementId::Name(format!("conflict-{}", lane.name).into()))
                .debug_selector(move || format!("conflict-{li}"))
                .role(Role::Button)
                .aria_label("1 conflict")
                .aria_description("Conflicts with main in 1 file — rebase now")
                .tooltip(tooltip("Conflicts with main in 1 file — rebase now"))
                .flex()
                .flex_none()
                .items_center()
                .gap(space::PX4)
                .h(control::PILL_HEIGHT)
                .px(space::PX7)
                .rounded(radius::PILL)
                .bg(t.warn_bg)
                .text_color(t.warn)
                .text_size(font::LABEL)
                .font_weight(font::SEMIBOLD)
                .whitespace_nowrap()
                .cursor_pointer()
                .tab_index(0)
                .focus_ring(t)
                .child(
                    Icon::new(IconName::Warning)
                        .size(pill::CONFLICT_ICON)
                        .color(t.warn),
                )
                .child("1 conflict")
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    run.start_conflict_rebase();
                })
        });

        let row = div()
            .id(ElementId::Name(format!("lane-{}", lane.name).into()))
            .debug_selector(move || selector)
            .role(Role::ListItem)
            // The row acts on Enter itself: the window's Enter must not commit too.
            .key_context(ACTIVATES_ON_ENTER)
            .aria_label(lane.name.clone())
            .aria_description(description)
            .aria_position_in_set(k)
            .aria_size_of_set(count)
            .aria_selected(is_selected)
            .tooltip(tooltip(lane_tooltip(lane)))
            .absolute()
            .left_0()
            .right_0()
            .top(row_top)
            .h(pxf(m.g.lh))
            .flex()
            .items_center()
            .gap(space::PX9)
            .pr(space::PX10)
            .when(can_drag, gpui::Styled::cursor_grab)
            .when(!can_drag, gpui::Styled::cursor_pointer)
            .tab_index(0)
            .focus_ring(t)
            .when(drop_target, |d| {
                d.bg(t.accent_soft)
                    .border_2()
                    .border_dashed()
                    .border_color(t.accent)
            })
            .when(!drop_target && is_selected, |d| {
                d.bg(t.surface).border_l_2().border_color(color)
            })
            .when(!drop_target && !is_selected && hl == Some(li), |d| {
                d.bg(t.surface)
            })
            .child(
                div()
                    .w(lane::BAR_WIDTH)
                    .flex_none()
                    .self_stretch()
                    .my(space::PX5)
                    .rounded_tr(lane::BAR_RADIUS)
                    .rounded_br(lane::BAR_RADIUS)
                    .bg(color),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(space::PX2)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::PX6)
                            .h(lane::NAME_LINE)
                            .line_height(lane::NAME_LINE)
                            .min_w_0()
                            .when(!is_head, |d| {
                                d.child(
                                    div().flex_none().child(
                                        Icon::new(lane_icon(lane))
                                            .size(lane::KIND_ICON)
                                            .color(t.muted),
                                    ),
                                )
                            })
                            .when(is_head, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .px(space::PX5)
                                        .rounded(radius::XS)
                                        .bg(color)
                                        .text_color(palette::INK_DARK)
                                        .font_family(fonts::MONO)
                                        .font_weight(font::SEMIBOLD)
                                        .text_size(font::PILL)
                                        .child("HEAD"),
                                )
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(font::UI)
                                    .font_weight(font::SEMIBOLD)
                                    .text_color(t.text)
                                    .child(lane_name(lane, t)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::PX6)
                            .h(lane::META_LINE)
                            .line_height(lane::META_LINE)
                            .font_family(fonts::MONO)
                            .font_weight(font::MEDIUM)
                            .text_size(font::CAPTION)
                            .text_color(t.muted)
                            .whitespace_nowrap()
                            .min_w_0()
                            // A long note is cut with an ellipsis; the tooltip has it whole.
                            .child(div().min_w_0().truncate().child(ahead_behind_label(lane)))
                            .children(pr_pill),
                    ),
            )
            .children(conflict_pill)
            .when(can_drag, |d| {
                d.on_drag(drag, |drag: &LaneDrag, _offset, _window, cx| {
                    let (name, color) = (drag.name.clone(), drag.color);
                    cx.new(|_| LaneDragPreview { name, color })
                })
            })
            .on_drag_move::<LaneDrag>(move |ev, _window, cx| {
                let src = ev.drag(cx).lane;
                drag_over(&move_app, li, ev, src);
            })
            .can_drop(move |value, _window, _cx| {
                // Only a branch takes a merge or a rebase.
                can_drag
                    && value
                        .downcast_ref::<LaneDrag>()
                        .is_some_and(|d| d.lane != li)
            })
            .on_drop(move |drag: &LaneDrag, window, _cx| {
                let at = window.mouse_position();
                let src = drag.lane;
                drop_app.update(|s| {
                    s.drag_over = None;
                    s.drop = Some(DropMenu {
                        src,
                        dst: li,
                        x: f64::from(f32::from(at.x)),
                        y: f64::from(f32::from(at.y)),
                    });
                    true
                });
            })
            .on_hover(move |hovered, _window, _cx| {
                let cur = hover_app.state().hover_lane;
                let next = if *hovered {
                    Some(li)
                } else if cur == Some(li) {
                    None
                } else {
                    cur
                };
                if next != cur {
                    hover_app.update(|s| {
                        s.hover_lane = next;
                        true
                    });
                }
            })
            .on_click(move |ev, _window, _cx| {
                // A click, Enter or Space: the newest commit (the lane shown again if hidden).
                click_app.go_to_lane(li);
                // A double-click checks the branch out (mouse only; the keyboard has the
                // branch menu, Shift+F10).
                if !ev.is_keyboard() && ev.click_count() >= 2 {
                    click_app.checkout(li);
                }
            })
            .on_key_down(move |ev: &KeyDownEvent, _window, cx| {
                // Shift+F10: the branch menu from the keyboard, beside the row.
                let k = &ev.keystroke;
                if k.key == "f10" && k.modifiers.shift {
                    cx.stop_propagation();
                    let origin = bounds.get().map_or(point(px(0.0), px(0.0)), |b| b.origin);
                    let at_y = origin.y + row_top + pxf(lh / 2.0);
                    key_app.update(|s| {
                        s.ctx = Some(ContextMenu {
                            x: f64::from(f32::from(origin.x)),
                            y: f64::from(f32::from(at_y)),
                            id: None,
                            lane: Some(li),
                        });
                        true
                    });
                }
            })
            .on_mouse_down(MouseButton::Right, move |ev, _window, cx| {
                cx.stop_propagation();
                menu_app.update(|s| {
                    s.ctx = Some(ContextMenu {
                        x: f64::from(f32::from(ev.position.x)),
                        y: f64::from(f32::from(ev.position.y)),
                        id: None,
                        lane: Some(li),
                    });
                    true
                });
            });
        Some(row.into_any_element())
    });

    div()
        .id("lane-col")
        .debug_selector(|| "lane-col".to_owned())
        .role(Role::List)
        .aria_label("Branch lanes")
        .aria_size_of_set(count)
        .relative()
        .flex_none()
        .w(width)
        .h_full()
        .overflow_hidden()
        .bg(t.panel)
        .border_r_1()
        .border_color(t.line)
        .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _window, cx| {
            let d = ev.delta.pixel_delta(px(super::WHEEL_LINE));
            this.scroll_y -= f64::from(f32::from(d.y));
            cx.notify();
        }))
        .child(axis)
        .children(rows)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(kind: Option<LaneKind>, note: Option<&str>) -> Lane {
        Lane {
            kind,
            note: note.map(str::to_owned),
            ..Lane::default()
        }
    }

    #[test]
    fn each_kind_of_lane_has_its_icon() {
        assert_eq!(
            lane_icon(&kind(Some(LaneKind::Local), None)),
            IconName::ForkRight
        );
        assert_eq!(lane_icon(&kind(None, None)), IconName::ForkRight);
        assert_eq!(
            lane_icon(&kind(Some(LaneKind::Remote), None)),
            IconName::Cloud
        );
        assert_eq!(
            lane_icon(&kind(Some(LaneKind::Detached), None)),
            IconName::MyLocation
        );
        assert_eq!(
            lane_icon(&kind(Some(LaneKind::Overflow), None)),
            IconName::MoreHoriz
        );
        assert_eq!(
            lane_icon(&kind(Some(LaneKind::Merged), Some("merged"))),
            IconName::CallMerge
        );
        assert_eq!(
            lane_icon(&kind(
                Some(LaneKind::Merged),
                Some("tagged, not on a branch")
            )),
            IconName::Sell
        );
    }

    #[test]
    fn only_branch_rows_can_be_dragged() {
        assert!(draggable(&kind(Some(LaneKind::Local), None)));
        assert!(draggable(&kind(Some(LaneKind::Remote), None)));
        assert!(draggable(&kind(None, None)));
        assert!(!draggable(&kind(Some(LaneKind::Merged), None)));
        assert!(!draggable(&kind(Some(LaneKind::Overflow), None)));
    }
}
