//! The Flows tab (ui-spec.md section 10): the shown flow as a sequence diagram
//! ([`super::sequence`]), the status card of "Find flows with Claude" in the words of the
//! analysis boards, the lines of a result found earlier with **Find flows again**, the entry
//! points in their groups while there is no result, and the footer of a result.
//!
//! Every text is `gitaverse_ui_model::architecture`'s (`flows_card`, `result_lines`,
//! `flows_footer_lines`, `flows_tab`, the `FlowLayout`); the store computes the sequence's layout
//! when the model, the comparison or the flow shown changes, and this view memoises the shapes of
//! its lines on that layout's `Arc`. The sequence is one tab stop: Up and Down move between the
//! messages, Left and Right between the participants, Enter selects, Escape clears; the same
//! steps are a numbered list a screen reader reads, because canvas lines are invisible to it.

use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::analysis::{Move, Phase};
use gitaverse_ui_model::architecture::{
    ArchFlows, ArchModel, ArchView, ElementId, ElementKind, FlowKind, FlowLayout, FlowRowKind,
    FlowsAction, FlowsCard, SEQUENCE_COLUMN_W, SEQUENCE_MARGIN, flows_card, flows_footer_lines,
    flows_tab, result_lines, sequence_highlight, tone_and_icon,
};
use gitaverse_ui_model::{AppState, AppStore};
use gitaverse_ui_theme::metrics::{font, icon, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, Progress, card, eyebrow_heading, heading, labelled, static_text,
};
use gitaverse_ui_theme::{Icon, IconName, Theme, fonts, theme};
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};

use super::ArchDiagram;
use super::sequence::{OnPick, SequenceGeometry, SequenceSpec, sequence};
use crate::labels::{DEPLOY, ENTRY_POINTS, FLOWS_FOOTER, SEQUENCE, STEPS, TO};
use crate::paint::{chip, chip_shape};
use crate::sizes::{FLOWS_CARD, SMALL_CHIP, SMALL_CHIP_ICON, f32_of};

/// The icon chip of the element `id` in its kind's colour (round for an actor); its marker
/// `<selector>-tone-<tone>-<shape>` carries the tone, as a card's markers do.
fn part_chip(model: &ArchModel, id: &ElementId, selector: &str, t: &Theme) -> Div {
    let (tone, icon) = tone_and_icon(model, id);
    let round = id.kind() == ElementKind::Actor;
    let debug = format!("{selector}-tone-{}-{}", tone.name(), chip_shape(round));
    chip(
        t.arch_color(tone),
        icon,
        SMALL_CHIP,
        SMALL_CHIP_ICON,
        round,
        t,
    )
    .debug_selector(move || debug)
}

/// What a card's button does, through the store.
fn run(action: FlowsAction, store: &AppStore) {
    match action {
        FlowsAction::Find | FlowsAction::FindAgain | FlowsAction::Retry => store.find_flows(),
        FlowsAction::Review => store.open_flows_consent(),
        FlowsAction::Cancel => store.cancel_flows(),
        FlowsAction::LowerEffort => store.retry_flows_lower_effort(),
        FlowsAction::AddKey | FlowsAction::Settings => store.open_analysis_settings(),
    }
}

/// The button of `action`: the first of a card is its primary one (Cancel and the settings
/// never are), Find wears `AutoAwesome` and Add an API key the key.
fn action_button(action: FlowsAction, primary: bool, store: &Arc<AppStore>) -> Button {
    let store = Arc::clone(store);
    let mut b =
        Button::new(action.name(), action.label()).on_click(move |_, _, _| run(action, &store));
    if primary && !matches!(action, FlowsAction::Cancel | FlowsAction::Settings) {
        b = b.primary();
    }
    match action {
        FlowsAction::Find | FlowsAction::FindAgain => b.icon(IconName::AutoAwesome),
        FlowsAction::AddKey => b.icon(IconName::Key),
        _ => b,
    }
}

/// The status card (the analysis boards' cards): its title, a failure's sentence, a run's
/// status with its progress, its sentences and its buttons.
fn status_card(c: &FlowsCard, store: &Arc<AppStore>, t: &Theme) -> AnyElement {
    let title = c.title.clone();
    let alert = c.alert.clone().map(|a| {
        let text = a.clone();
        labelled("arch-flows-alert", a.clone())
            .debug_selector(move || format!("arch-flows-alert:{text}"))
            .role(Role::Alert)
            .text_size(font::UI)
            .text_color(t.del)
            .child(a)
    });
    let status = c.status.clone().map(|st| {
        let text = st.clone();
        div()
            .flex()
            .flex_col()
            .gap(space::PX6)
            .child(
                labelled("arch-flows-status", st.clone())
                    .debug_selector(move || format!("arch-flows-status:{text}"))
                    .role(Role::Status)
                    .text_size(font::UI)
                    .child(st.clone()),
            )
            .child(
                div()
                    .debug_selector(|| "arch-flows-progress".to_owned())
                    .child(
                        Progress::fill("arch-flows-progress", c.phase.map(Phase::percent))
                            .label(st),
                    ),
            )
    });
    let lines = c.lines.iter().enumerate().map(|(i, line)| {
        let text = line.clone();
        labelled(
            SharedString::from(format!("arch-flows-line-{i}")),
            line.clone(),
        )
        .debug_selector(move || format!("arch-flows-line:{text}"))
        .text_size(font::UI)
        .text_color(t.muted)
        .child(line.clone())
    });
    let buttons = c
        .actions
        .iter()
        .enumerate()
        .map(|(i, a)| action_button(*a, i == 0, store));
    let debug_title = title.clone();
    card(t)
        .id("arch-flows-card")
        .debug_selector(|| "arch-flows-card".to_owned())
        .w(FLOWS_CARD)
        .max_w_full()
        .text_color(t.text)
        .child(
            heading("arch-flows-card-title", title.clone(), 3)
                .debug_selector(move || format!("arch-flows-card-title:{debug_title}"))
                .text_size(font::BODY)
                .child(title),
        )
        .children(alert)
        .children(status)
        .children(lines)
        .child(div().flex().flex_wrap().gap(space::PX8).children(buttons))
        .into_any_element()
}

/// The footer of a result, as the boards': who answered, the tokens, the cost, what was dropped.
fn footer(r: &ArchFlows, t: &Theme) -> AnyElement {
    div()
        .id("arch-flows-footer")
        .debug_selector(|| "arch-flows-footer".to_owned())
        .role(Role::ContentInfo)
        .aria_label(FLOWS_FOOTER)
        .flex()
        .flex_none()
        .flex_wrap()
        .gap(space::PX12)
        .px(space::PX12)
        .py(space::PX6)
        .border_t_1()
        .border_color(t.line)
        .bg(t.panel)
        .text_size(font::SMALL)
        .text_color(t.muted)
        .children(
            flows_footer_lines(r)
                .into_iter()
                .enumerate()
                .map(|(i, line)| {
                    let text = line.clone();
                    labelled(
                        SharedString::from(format!("arch-flows-footer-{i}")),
                        line.clone(),
                    )
                    .debug_selector(move || format!("arch-flows-footer:{text}"))
                    .child(line)
                }),
        )
        .into_any_element()
}

/// The entry points in their groups (ui-spec.md section 10): what Claude would be asked about.
fn entry_points(model: &ArchModel, t: &Theme) -> Vec<AnyElement> {
    let tab = flows_tab(model);
    if tab.groups.is_empty() {
        return Vec::new();
    }
    let groups = tab.groups.iter().map(|g| {
        card(t)
            .gap(space::PX4)
            .child(eyebrow_heading(
                SharedString::from(format!("arch-entry-head-{}", g.title)),
                g.title,
                t,
            ))
            .children(g.rows.iter().enumerate().map(|(i, r)| {
                let text = format!("{} · {} · {}", r.text, r.container_name, r.place);
                let debug = format!("arch-entry-{}-{i}", g.title);
                labelled(
                    SharedString::from(format!("arch-entry-{}-{i}", g.title)),
                    text,
                )
                .debug_selector({
                    let debug = debug.clone();
                    move || debug
                })
                .flex()
                .items_center()
                .gap(space::PX8)
                .text_size(font::SMALL)
                .child(part_chip(model, &r.container, &format!("{debug}-chip"), t))
                .child(div().font_family(fonts::MONO).child(r.text.clone()))
                .child(div().text_color(t.muted).child(r.container_name.clone()))
                .child(
                    div()
                        .font_family(fonts::MONO)
                        .text_color(t.faint)
                        .child(r.place.clone()),
                )
            }))
            .into_any_element()
    });
    std::iter::once(eyebrow_heading("arch-entry-points", ENTRY_POINTS, t).into_any_element())
        .chain(groups)
        .collect()
}

/// The accessible name of the message in row `row` ("3. api to db: store the order"), or a
/// block's title.
fn row_name(layout: &FlowLayout, row: usize) -> Option<String> {
    let r = layout.rows.get(row)?;
    match r.kind {
        FlowRowKind::Message {
            number, from, to, ..
        } => {
            let name = |k: usize| layout.participants.get(k).map(|p| p.title.as_str());
            Some(format!(
                "{number}. {} {TO} {}: {}",
                name(from)?,
                name(to)?,
                r.text
            ))
        }
        FlowRowKind::BlockStart(_) => Some(r.text.clone()),
        FlowRowKind::BlockEnd(_) => None,
    }
}

/// The steps as a numbered list for screen readers: static text with roles, laid out in no
/// room, because the canvas's lines are invisible to assistive technology.
fn steps_list(layout: &FlowLayout) -> AnyElement {
    div()
        .id("arch-flow-steps")
        .debug_selector(|| "arch-flow-steps".to_owned())
        .role(Role::List)
        .aria_label(format!("{}, {STEPS}", layout.title))
        .absolute()
        .top_0()
        .left_0()
        .size_0()
        .overflow_hidden()
        .children((0..layout.rows.len()).filter_map(|row| {
            let name = row_name(layout, row)?;
            Some(
                labelled(SharedString::from(format!("arch-flow-step-{row}")), name)
                    .debug_selector(move || format!("arch-flow-step-{row}"))
                    .role(Role::ListItem),
            )
        }))
        .into_any_element()
}

impl ArchDiagram {
    /// The shapes of `layout`'s lines, built once per laid-out sequence.
    fn geometry_of(&mut self, layout: &Arc<FlowLayout>) -> Rc<SequenceGeometry> {
        if let Some((l, g)) = &self.sequence
            && Arc::ptr_eq(l, layout)
        {
            return Rc::clone(g);
        }
        let g = Rc::new(SequenceGeometry::of(layout));
        self.sequence = Some((Arc::clone(layout), Rc::clone(&g)));
        self.sequences_built += 1;
        g
    }

    /// The scroll handle of the sequence of `flow`: another flow starts scrolled to its left
    /// edge.
    fn sequence_scroll_for(&mut self, flow: &ElementId) -> ScrollHandle {
        if self.sequence_scroll.0.as_ref() != Some(flow) {
            self.sequence_scroll = (Some(flow.clone()), ScrollHandle::new());
        }
        self.sequence_scroll.1.clone()
    }

    /// Scrolls the sequence across so that its span from `left` to `right` (layout units,
    /// pixels at 100 %), with the sequence's margin around it, is in the pane; nothing moves
    /// when it already is, or before the pane was laid out.
    fn reveal_sequence_span(&self, left: f64, right: f64) {
        let handle = &self.sequence_scroll.1;
        let width = f64::from(f32::from(handle.bounds().size.width));
        let max = f64::from(f32::from(handle.max_offset().x));
        if width <= 0.0 || max <= 0.0 {
            return;
        }
        let (left, right) = (left - SEQUENCE_MARGIN, right + SEQUENCE_MARGIN);
        let mut offset = handle.offset();
        let shown = -f64::from(f32::from(offset.x));
        let to = if left < shown {
            left
        } else if right > shown + width {
            right - width
        } else {
            return;
        };
        offset.x = px(-f32_of(to.clamp(0.0, max)));
        handle.set_offset(offset);
    }

    /// The Flows tab of `v`.
    pub(super) fn flows_tab(
        &mut self,
        s: &AppState,
        v: &ArchView,
        model: &ArchModel,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let store = self.app_store(cx);
        let status = flows_card(s, v).map(|c| status_card(&c, &store, &t));
        let shown = v.flows.shown().cloned();
        let results = result_lines(v)
            .into_iter()
            .enumerate()
            .map(|(i, line)| {
                let text = line.clone();
                static_text(SharedString::from(format!("arch-flows-result-{i}")), line)
                    .debug_selector(move || format!("arch-flows-result:{text}"))
                    .text_size(font::SMALL)
                    .text_color(t.muted)
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        // A result found earlier offers to find the flows again (a card's button does while
        // one shows).
        let again = (status.is_none() && shown.is_some() && v.flows.found_at_ms.is_some())
            .then(|| action_button(FlowsAction::FindAgain, false, &store));
        let flow = if let Some(layout) = v.flows.layout.clone() {
            Some(self.flow_section(v, &layout, &store, &t, window, cx))
        } else {
            self.sequence_place.set(None);
            None
        };
        let entries = if shown.is_none() {
            entry_points(model, &t)
        } else {
            Vec::new()
        };
        div()
            .id("arch-flows")
            .debug_selector(|| "arch-flows".to_owned())
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .id("arch-flows-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::PX12)
                            .p(space::PX16)
                            .children(status)
                            .when(!results.is_empty() || again.is_some(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(space::PX12)
                                        .children(results)
                                        .children(again),
                                )
                            })
                            .children(flow)
                            .children(entries),
                    ),
            )
            .children(shown.as_deref().map(|r| footer(r, &t)))
            .into_any_element()
    }

    /// The shown flow: its heading (the deploy word, its title, "AI, cited" for a flow from
    /// Claude), the sequence in a pane that scrolls across under a scrollbar (the keyboard scrolls
    /// the participant it reaches into the pane), its note and its steps as a list.
    fn flow_section(
        &mut self,
        v: &ArchView,
        layout: &Arc<FlowLayout>,
        store: &Arc<AppStore>,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let geometry = self.geometry_of(layout);
        let hl = sequence_highlight(v, layout);
        let focused = self.focus.is_focused(window);
        let focus_visible = focused && window.last_input_was_keyboard();
        let spec = SequenceSpec {
            view: v,
            layout,
            geometry,
            highlight: hl.as_ref(),
            focused,
            focus_visible,
            place: Rc::clone(&self.sequence_place),
        };
        let pick = Arc::clone(store);
        let on_message: OnPick = Rc::new(move |row, _, _| pick.select_flow_step(Some(row)));
        let ids: Vec<ElementId> = layout.participants.iter().map(|p| p.id.clone()).collect();
        let part = Arc::clone(store);
        let on_participant: OnPick = Rc::new(move |i, _, _| {
            if let Some(id) = ids.get(i) {
                part.select_flow_step(None);
                part.select_arch_element(Some(id.clone()));
                part.set_arch_cursor(Some(id.clone()));
            }
        });
        let drawing = sequence(&spec, t, store, &on_message, &on_participant);
        let title = flow_heading(layout.kind, &layout.title);
        let ai = layout.marker.map(|m| {
            labelled("arch-flow-ai", m)
                .debug_selector(move || format!("arch-flow-ai:{m}"))
                .flex()
                .flex_none()
                .items_center()
                .gap(space::PX4)
                .px(space::PX6)
                .py(space::PX2)
                .rounded(radius::PILL)
                .border_1()
                .border_color(t.line2)
                .text_size(font::CAPTION)
                .text_color(t.muted)
                .child(
                    Icon::new(IconName::AutoAwesome)
                        .size(icon::SMALL)
                        .color(t.accent),
                )
                .child(m)
        });
        let note = layout.note.clone().map(|n| {
            let text = n.clone();
            labelled("arch-flow-note", n.clone())
                .debug_selector(move || format!("arch-flow-note:{text}"))
                .flex()
                .items_center()
                .gap(space::PX6)
                .text_size(font::SMALL)
                .text_color(t.text)
                .child(Icon::new(IconName::Warning).size(icon::SMALL).color(t.warn))
                .child(div().flex_1().min_w_0().child(n))
        });
        let id = layout.flow.to_string();
        let debug = format!("arch-flow-sequence-{id}");
        let scroll = self.sequence_scroll_for(&layout.flow);
        // The drawing scrolls across inside the frame; the frame, its focus ring and the
        // scrollbar stay put. The scrollbar always shows while the sequence is wider than the
        // pane (the library hides it when everything fits): a cut column gives no other hint.
        let viewport = div()
            .id("arch-flow-sequence-scroll")
            .debug_selector(|| "arch-flow-sequence-scroll".to_owned())
            .max_w_full()
            .overflow_x_scroll()
            .track_scroll(&scroll)
            .child(drawing);
        let scrollbar = div()
            .debug_selector(|| "arch-flow-scrollbar".to_owned())
            .absolute()
            .inset_0()
            .child(Scrollbar::horizontal(&scroll).mode(ScrollbarMode::Always));
        let canvas = div()
            .id("arch-flow-sequence")
            .debug_selector(move || debug)
            .track_focus(&self.focus)
            .role(Role::Group)
            .aria_label(format!("{}, {SEQUENCE}", layout.title))
            .relative()
            .max_w_full()
            .rounded(radius::FIELD)
            .border_1()
            .border_color(t.line)
            .on_key_down(cx.listener(Self::on_flow_key))
            .child(viewport)
            .child(steps_list(layout))
            .child(scrollbar)
            .when(focus_visible, |d| {
                d.child(
                    div()
                        .debug_selector(|| "arch-flow-focus-frame".to_owned())
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(radius::FIELD)
                        .border_2()
                        .border_color(t.focus),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(space::PX8)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space::PX8)
                    .child(eyebrow_heading(
                        SharedString::from(format!("arch-flow-head-{id}")),
                        &title,
                        t,
                    ))
                    .children(ai),
            )
            .child(canvas)
            .children(note)
            .into_any_element()
    }

    /// A key on the sequence (ui-spec.md section 10): Up and Down move between the messages,
    /// Left and Right between the participants, Enter or Space selects the keyboard's message
    /// (or the keyboard's participant), Escape clears the selected message.
    #[expect(
        clippy::many_single_char_names,
        reason = "the views' names: e the event, m its modifiers, s state, v view, p participant"
    )]
    fn on_flow_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let ks = &e.keystroke;
        let m = ks.modifiers;
        if m.control || m.alt || m.platform || m.function {
            return;
        }
        let store = self.app_store(cx);
        let s = store.state();
        let Some(v) = s.active_architecture() else {
            return;
        };
        let Some(layout) = v.flows.layout.clone() else {
            return;
        };
        let (cursor, step, step_cursor) = (v.cursor.clone(), v.flows.step, v.flows.step_cursor);
        drop(s);
        match ks.key.as_str() {
            "up" => store.move_flow_step(Move::Up),
            "down" => store.move_flow_step(Move::Down),
            key @ ("left" | "right") => {
                let last = layout.participants.len().saturating_sub(1);
                let at = cursor.as_ref().and_then(|c| layout.participant_of(c));
                let next = match (at, key) {
                    (None, "left") => last,
                    (None, _) => 0,
                    (Some(i), "left") => i.saturating_sub(1),
                    (Some(i), _) => (i + 1).min(last),
                };
                let Some(p) = layout.participants.get(next) else {
                    return;
                };
                store.set_arch_cursor(Some(p.id.clone()));
                let half = SEQUENCE_COLUMN_W / 2.0;
                self.reveal_sequence_span(p.x - half, p.x + half);
                cx.notify();
            }
            "enter" | "space" => match (step_cursor, cursor) {
                (Some(row), _) => store.select_flow_step(Some(row)),
                (None, Some(id)) => {
                    store.select_flow_step(None);
                    store.select_arch_element(Some(id));
                }
                (None, None) => store.move_flow_step(Move::Down),
            },
            "escape" if step.is_some() => store.select_flow_step(None),
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
    }
}

/// The heading of a flow: a deploy flow reads "Deploy · <title>", unless its title already is
/// "Deploy" (ignoring case and surrounding spaces), which it reads as is; other kinds read their
/// title.
fn flow_heading(kind: FlowKind, title: &str) -> String {
    if kind != FlowKind::Deploy || title.trim().eq_ignore_ascii_case(DEPLOY) {
        title.to_owned()
    } else {
        format!("{DEPLOY} · {title}")
    }
}

#[cfg(test)]
#[path = "flows_tests.rs"]
mod tests;
