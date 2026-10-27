//! The lane column of the Universe (TS `.lane-col` of `Universe.tsx`): one row per visible
//! lane with its colour bar, HEAD pill, name, ahead/behind, PR and conflict pills. Rows are
//! drag sources and drop targets: dropping one lane on another opens the drop menu (merge,
//! rebase, interactive rebase, pull request), which `gitaverse-ui-overlays` shows from
//! `AppState::drop`.

use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::demo::lane as demo_lane;
use gitaverse_ui_model::graph::{ahead_behind_label, head_of};
use gitaverse_ui_model::{AppState, AppStore, ContextMenu, DropMenu, RightPanelMode};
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

/// The name of a lane with its folder prefix in `--faint` (TS: the two spans of the row).
fn lane_name(name: &str, t: &Theme) -> StyledText {
    let split = name.rfind('/').map_or(0, |i| i + 1);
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
    let width = layout::LANE_COLUMN.resolve(window.viewport_size().width);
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
        .when(!narrow, |d| {
            d.child("Branch lanes · drag onto another to merge or rebase")
        });

    let rows = m.vis.iter().enumerate().filter_map(|(k, &li)| {
        let lane = s.lanes.get(li)?;
        let color = lane_rgba(s, li, t);
        let is_head = li == head_lane;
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
        let mut description = ahead_behind_label(lane);
        if is_head {
            description.insert_str(0, "HEAD · ");
        }
        description.push_str(" · Double-click to checkout · drag to merge/rebase");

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
                .px(pill::PADDING_X)
                .py(pill::PR_PADDING_Y)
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
            .role(Role::Button)
            .aria_label(lane.name.clone())
            .aria_description(description)
            .tooltip(tooltip("Double-click to checkout · drag to merge/rebase"))
            .absolute()
            .left_0()
            .right_0()
            .top(row_top)
            .h(pxf(m.g.lh))
            .flex()
            .items_center()
            .gap(space::PX9)
            .pr(space::PX10)
            .cursor_grab()
            .tab_index(0)
            .focus_ring(t)
            .when(drop_target, |d| {
                d.bg(t.accent_soft)
                    .border_2()
                    .border_dashed()
                    .border_color(t.accent)
            })
            .when(!drop_target && hl == Some(li), |d| d.bg(t.surface))
            .child(
                div()
                    .w(lane::BAR_WIDTH)
                    .flex_none()
                    .self_stretch()
                    .my(space::PX8)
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
                    .gap(space::PX3)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::PX6)
                            .min_w_0()
                            .when(is_head, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .px(space::PX5)
                                        .py(space::PX2)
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
                                    .child(lane_name(&lane.name, t)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::PX6)
                            .font_family(fonts::MONO)
                            .font_weight(font::MEDIUM)
                            .text_size(font::CAPTION)
                            .text_color(t.muted)
                            .whitespace_nowrap()
                            .child(ahead_behind_label(lane))
                            .children(pr_pill),
                    ),
            )
            .children(conflict_pill)
            .on_drag(drag, |drag: &LaneDrag, _offset, _window, cx| {
                let (name, color) = (drag.name.clone(), drag.color);
                cx.new(|_| LaneDragPreview { name, color })
            })
            .on_drag_move::<LaneDrag>(move |ev, _window, cx| {
                let src = ev.drag(cx).lane;
                drag_over(&move_app, li, ev, src);
            })
            .can_drop(move |value, _window, _cx| {
                value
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
                let s = click_app.state();
                if let Some(head) = head_of(&s.commits, li) {
                    let id = head.id.clone();
                    click_app.select(&id);
                }
                if ev.click_count() >= 2 {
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
