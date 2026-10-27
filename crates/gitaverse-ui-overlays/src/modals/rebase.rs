//! The interactive rebase dialog (TS `InteractiveRebaseDialog`): the todo list, oldest first,
//! with an action per commit, a reword field, drag to reorder, and the preview of the result.
//!
//! Keyboard (the window's keyboard map, TS `keyboard.ts`): P R S F E D set the focused row's
//! action, Up and Down move the focus, Alt+Up and Alt+Down move the row, Enter starts the
//! rebase.

use std::sync::Arc;

use gitaverse_ui_model::demo::{sha, short_sha};
use gitaverse_ui_model::graph::head_of;
use gitaverse_ui_model::rebase::{REBASE_ACTIONS, move_item, plan_rebase};
use gitaverse_ui_model::{AppState, AppStore, RebaseAction};
use gitaverse_ui_theme::metrics::{font, line_height, radius, row, space};
use gitaverse_ui_theme::widgets::{Button, bare_input, eyebrow_heading};
use gitaverse_ui_theme::{Icon, IconName, Theme, css_color, fonts, palette as colors, theme};
use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement,
    Render, Rgba, Role, SharedString, StatefulInteractiveElement as _, Styled, Window, div,
    prelude::FluentBuilder as _, relative,
};

use super::dialogs::{cancel_button, close_x, mono_label, sub_id};
use super::{Modals, sync_input};
use crate::metrics::{dialog, rebase as m};
use crate::widgets::{Select, SelectMsg};

/// The colour of an action's name (TS `ACTION_COLORS`; `edit` is the lane blue `#56B4E9`).
pub fn action_color(action: RebaseAction, t: &Theme) -> Rgba {
    match action {
        RebaseAction::Pick => t.text,
        RebaseAction::Reword => t.accent,
        RebaseAction::Squash | RebaseAction::Fixup => t.warn,
        RebaseAction::Edit => colors::LANE_COLORS[0],
        RebaseAction::Drop => t.del,
    }
}

/// What is dragged when a todo row is dragged: its index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TodoDrag {
    /// The row's index when the drag started.
    pub from: usize,
}

/// The row under the pointer while a todo row is dragged.
struct TodoDragPreview(SharedString);

impl Render for TodoDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .px(space::PX8)
            .py(space::PX4)
            .rounded(radius::FIELD)
            .border_1()
            .border_color(t.accent)
            .bg(t.raised)
            .text_color(t.text)
            .text_size(font::UI)
            .child(self.0.clone())
    }
}

impl Modals {
    /// TS `InteractiveRebaseDialog`.
    pub(super) fn interactive_rebase_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let lane = s.lanes.get(s.ir_lane);
        let onto = s.lanes.get(s.ir_onto);
        let onto_head = head_of(&s.commits, s.ir_onto);
        let plan = plan_rebase(&s.ir);
        let lane_color = lane
            .and_then(|l| css_color(&l.color, &t))
            .unwrap_or(t.accent);
        let onto_color = onto
            .and_then(|l| css_color(&l.color, &t))
            .unwrap_or(t.accent);
        let lane_name = lane.map_or("", |l| l.name.as_str());
        let onto_name = onto.map_or("", |l| l.name.as_str());
        let view = cx.entity().downgrade();
        let mut rows: Vec<AnyElement> = Vec::with_capacity(s.ir.len());
        for (i, r) in s.ir.iter().enumerate() {
            let reword = (r.action == RebaseAction::Reword).then(|| {
                let input = self.reword_input(&r.id, window, cx);
                sync_input(&input, &r.msg, window, cx);
                input
            });
            let select_id: SharedString = format!("ir-action-{}", r.id).into();
            let open = self.open_select.as_ref() == Some(&select_id);
            let options: Vec<SharedString> =
                REBASE_ACTIONS.iter().map(|a| a.as_str().into()).collect();
            let selected = REBASE_ACTIONS
                .iter()
                .position(|a| *a == r.action)
                .unwrap_or(0);
            let pick = Arc::clone(store);
            let select_view = view.clone();
            let id = select_id.clone();
            let select = Select::new(
                select_id.clone(),
                format!("Action for {}", short_sha(&r.id)),
                options,
                selected,
                open,
            )
            .width(m::SELECT_WIDTH)
            .color(action_color(r.action, &t))
            .on_msg(move |msg, _, cx| {
                if let SelectMsg::Pick(k) = msg
                    && let Some(action) = REBASE_ACTIONS.get(k).copied()
                {
                    pick.update(|s| match s.ir.get_mut(i) {
                        Some(item) if item.action != action => {
                            item.action = action;
                            true
                        }
                        _ => false,
                    });
                }
                let id = id.clone();
                select_view
                    .update(cx, |this, cx| {
                        this.open_select = (msg == SelectMsg::Open).then_some(id);
                        cx.notify();
                    })
                    .ok();
            });
            let focus_store = Arc::clone(store);
            let drop_store = Arc::clone(store);
            let dropped = r.action == RebaseAction::Drop;
            let msg: SharedString = r.msg.clone().into();
            let preview = msg.clone();
            let row_id = r.id.clone();
            rows.push(
                div()
                    .id(sub_id("ir-row", &r.id))
                    .debug_selector(move || format!("ir-row-{row_id}"))
                    .role(Role::ListItem)
                    .aria_label(format!(
                        "{} {} {}",
                        r.action.as_str(),
                        short_sha(&r.id),
                        r.msg
                    ))
                    .flex()
                    .items_center()
                    .gap(space::PX8)
                    .h(row::REBASE_ITEM)
                    .px(space::PX8)
                    .rounded(radius::FIELD)
                    .border_1()
                    .border_color(if i == s.ir_focus { t.accent } else { t.line })
                    .bg(if i == s.ir_focus {
                        t.accent_soft
                    } else {
                        t.surface
                    })
                    .when(dropped, |d| d.opacity(0.5))
                    .on_drag(TodoDrag { from: i }, move |_, _, _, cx| {
                        cx.new(|_| TodoDragPreview(preview.clone()))
                    })
                    .drag_over::<TodoDrag>(move |style, _, _, _| style.border_color(t.accent))
                    .on_drop(move |drag: &TodoDrag, _, _| {
                        if drag.from == i {
                            return;
                        }
                        let from = drag.from;
                        drop_store.update(|s| {
                            s.ir = move_item(&s.ir, from, i);
                            s.ir_focus = i;
                            true
                        });
                    })
                    .on_click(move |_, _, _| {
                        focus_store.update(|s| {
                            if s.ir_focus == i {
                                return false;
                            }
                            s.ir_focus = i;
                            true
                        });
                    })
                    .child(Icon::new(IconName::DragIndicator).color(t.faint))
                    .child(select)
                    .child(mono_label(short_sha(&r.id), t.muted))
                    .child(match reword {
                        Some(input) => div()
                            .flex_1()
                            .min_w_0()
                            .h(m::REWORD_HEIGHT)
                            .flex()
                            .items_center()
                            .px(space::PX8)
                            .rounded(radius::ROW)
                            .border_1()
                            .border_color(t.accent)
                            .bg(t.bg)
                            // TS set `outline: 0` inline on this field: no focus ring.
                            .child(
                                bare_input(
                                    &input,
                                    format!("New message for {}", short_sha(&r.id)),
                                    &t,
                                    window,
                                    cx,
                                )
                                .shadow(Vec::new()),
                            )
                            .into_any_element(),
                        None => div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(font::UI)
                            .when(dropped, Styled::line_through)
                            .child(msg)
                            .into_any_element(),
                    })
                    .into_any_element(),
            );
        }
        let edges = plan.iter().map(|x| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .child(
                    div()
                        .w(m::PLAN_EDGE)
                        .h(m::PLAN_EDGE_HEIGHT)
                        .bg(lane_color)
                        .flex_none(),
                )
                .child(
                    div()
                        .size(m::PLAN_DOT)
                        .rounded_full()
                        .border_2()
                        .border_color(lane_color)
                        .bg(t.panel)
                        .flex_none()
                        .id(sub_id("ir-plan-dot", &x.id))
                        .tooltip(gitaverse_ui_theme::widgets::tooltip(x.msg.clone())),
                )
        });
        let list = plan.iter().map(|x| {
            let id = x.id.clone();
            div()
                .flex()
                .items_center()
                .gap(space::PX8)
                .text_size(font::UI)
                .child(
                    div()
                        .size(m::LIST_DOT)
                        .rounded_full()
                        .bg(lane_color)
                        .flex_none(),
                )
                .child(mono_label(sha(&format!("{}'", x.id), 7), t.faint))
                .child(div().flex_1().min_w_0().truncate().child(x.msg.clone()))
                .child(
                    div()
                        .when_some(x.n, |d, n| {
                            d.debug_selector(move || format!("ir-plan-n-{id}"))
                                .child(format!("×{n}"))
                        })
                        .font_family(fonts::MONO)
                        .font_weight(font::MEDIUM)
                        .text_size(font::CAPTION)
                        .text_color(t.warn),
                )
        });
        let run = Arc::clone(store);
        div()
            .w(dialog::INTERACTIVE_REBASE)
            .max_w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX10)
                    .px(m::PADDING_X)
                    .py(m::HEAD_PADDING_Y)
                    .border_b_1()
                    .border_color(t.line)
                    .child(
                        Icon::new(IconName::Reorder)
                            .size(gitaverse_ui_theme::metrics::icon::DIALOG)
                            .color(t.accent),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(font::TITLE)
                            .font_weight(font::SEMIBOLD)
                            .child(format!("Interactive rebase {lane_name} onto {onto_name}")),
                    )
                    .child(close_x(store, "interactive rebase", t.muted)),
            )
            .child(
                div()
                    .flex()
                    .child(
                        div()
                            .w(relative(m::LEFT_SHARE))
                            .min_w_0()
                            .px(m::PADDING_X)
                            .py(m::HEAD_PADDING_Y)
                            .flex()
                            .flex_col()
                            .gap(space::PX6)
                            .border_r_1()
                            .border_color(t.line)
                            .child(
                                eyebrow_heading(
                                    "ir-todo-head",
                                    "Oldest first · drag to reorder",
                                    &t,
                                )
                                .mb(space::PX4),
                            )
                            .children(rows)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(space::PX12)
                                    .mt(space::PX8)
                                    .font_family(fonts::MONO)
                                    .font_weight(font::MEDIUM)
                                    .text_size(font::CAPTION)
                                    .text_color(t.faint)
                                    .children(
                                        [
                                            "P pick",
                                            "R reword",
                                            "S squash",
                                            "F fixup",
                                            "E edit",
                                            "D drop",
                                            "Alt ↑↓ move",
                                        ]
                                        .map(|k| div().child(k)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(m::PADDING_X)
                            .py(m::HEAD_PADDING_Y)
                            .flex()
                            .flex_col()
                            .gap(space::PX10)
                            .bg(t.panel)
                            .child(eyebrow_heading("ir-preview-head", "Result preview", &t))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .pt(space::PX14)
                                    .pb(space::PX6)
                                    .px(space::PX4)
                                    .child(
                                        div()
                                            .size(m::ONTO_DOT)
                                            .rounded_full()
                                            .bg(onto_color)
                                            .flex_none(),
                                    )
                                    .children(edges),
                            )
                            .child(mono_label(
                                format!(
                                    "onto {onto_name} · {}",
                                    onto_head.map(|c| short_sha(&c.id)).unwrap_or_default()
                                ),
                                t.muted,
                            ))
                            .children(list),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX8)
                    .px(m::PADDING_X)
                    .py(m::FOOT_PADDING_Y)
                    .border_t_1()
                    .border_color(t.line)
                    .child(
                        div()
                            .flex_1()
                            .text_color(t.muted)
                            .text_size(font::CODE)
                            .line_height(relative(line_height::TOAST))
                            .child(
                                "The original commits stay reachable — Undo restores the branch.",
                            ),
                    )
                    .child(cancel_button(store))
                    .child(
                        Button::new("ir-start", "Start rebase ↵")
                            .medium()
                            .primary()
                            .on_click(move |_, _, _| run.run_interactive_rebase()),
                    ),
            )
            .into_any_element()
    }
}
