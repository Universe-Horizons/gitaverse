//! The 3-pane merge tool for the conflicted file of the scripted rebase (TS
//! `src/components/diff/MergeTool.tsx`): the current, base (optional) and incoming panes with
//! one checkbox per side and conflict, take-all, Mark resolved, and the merged output with
//! conflict markers where no side is chosen.
//!
//! Every control is a tab stop (the checkboxes are GPUI Kit checkboxes, toggled by Space); the
//! output lines are list items named by their line number and text.

use std::sync::Arc;

use gitaverse_ui_model::demo::merge_blocks;
use gitaverse_ui_model::merge::{
    ConflictSide, OutputKind, OutputLine, merge_output, take_all, unresolved_count,
};
use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_model::{AppStore, BottomPane, MergeBlock, MergeChoices};
use gitaverse_ui_theme::StoreHandle;
use gitaverse_ui_theme::metrics::{self, diff as diff_metrics, font, line_height, row, space};
use gitaverse_ui_theme::widgets::{
    Button, IconButton, MeasuredWidth, hide_panel_button, labelled, pane_head, static_text,
};
use gitaverse_ui_theme::{
    Icon, IconName, StatusBadge, Theme, fonts, lane_color, palette, path_label, theme,
};
use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, Rgba, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::checkbox::Checkbox;
use gpui_component::scroll::{Scrollable, ScrollableElement as _};

use crate::chip::Chip;
use crate::panes::{
    MERGE_PATH, OUTPUT_NOTE, Pane, check_id, conflict_count, conflict_label, is_taken, panes,
    status_label, take_label, toggled,
};
use crate::sizes as head_sizes;

/// The current pane's colour (TS `'#56B4E9'`, the first lane colour).
const CURRENT_COLOR: usize = 0;
/// The incoming pane's colour (TS `'#7FA7FF'`, the fifth lane colour).
const INCOMING_COLOR: usize = 4;
/// The coloured bar left of a conflict block (TS `borderLeft: 3px solid`).
const CONFLICT_BAR: Pixels = px(3.0);
/// The pane dot (TS `width: 8, height: 8`).
const PANE_DOT: Pixels = px(8.0);
/// The close button's glyph (TS `fontSize: 18`).
const CLOSE_ICON: Pixels = px(18.0);
/// The right padding of an output line number (TS `paddingRight: 10`).
const OUTPUT_NUMBER_PADDING: Pixels = px(10.0);

/// The button that ends the merge of the file.
const MARK_RESOLVED: &str = "Mark resolved";

/// The merge tool; build it with `cx.new(|cx| MergeTool::new(store, cx))`.
pub struct MergeTool {
    store: Entity<StoreHandle>,
    blocks: Vec<MergeBlock>,
    width: MeasuredWidth,
}

impl MergeTool {
    /// A merge tool over `store`, re-rendered on every store change.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            blocks: merge_blocks(),
            width: MeasuredWidth::default(),
        }
    }
}

/// The colour of a pane's dot and conflict bar.
fn pane_color(p: Pane, t: &Theme) -> Rgba {
    match p {
        Pane::Current => lane_color(CURRENT_COLOR),
        Pane::Base => t.line2,
        Pane::Incoming => lane_color(INCOMING_COLOR),
    }
}

impl Render for MergeTool {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        let store = Arc::clone(self.store.read(cx).store());
        let t = *theme(cx);
        let mc = &s.mc;
        let total = conflict_count(&self.blocks);
        let unresolved = unresolved_count(&self.blocks, mc);
        let all_chosen = unresolved == 0;

        let take_chip = |side: ConflictSide, id: &'static str| {
            let store = Arc::clone(&store);
            Chip::new(id, take_label(side)).on_click(move |_, _, _| {
                store.update(|s| {
                    s.mc = take_all(side);
                    true
                });
            })
        };

        let narrow = self.width.get() < head_sizes::MERGE_ONE_ROW_FROM;
        let status = status_label(unresolved, total);
        let status_debug = format!("merge-status:{status}");
        let title = [
            StatusBadge::new("merge", "!").into_any_element(),
            labelled("merge-path", MERGE_PATH)
                .min_w_0()
                .truncate()
                .font_family(fonts::MONO)
                .font_weight(font::MEDIUM)
                .text_size(font::UI)
                .child(path_label(MERGE_PATH, &t))
                .into_any_element(),
            // Announced when it changes (TS: plain text the reader found in the header).
            labelled("merge-status", status.clone())
                .role(Role::Status)
                .debug_selector(move || status_debug)
                .flex_none()
                .text_color(t.muted)
                .text_size(font::SMALL)
                .child(status)
                .into_any_element(),
        ];
        let base_store = Arc::clone(&store);
        let resolve_store = Arc::clone(&store);
        let actions = [
            Chip::new("merge-show-base", "Show base")
                .pressed(s.show_base)
                .on_click(move |_, _, _| {
                    base_store.update(|s| {
                        s.show_base = !s.show_base;
                        true
                    });
                })
                .into_any_element(),
            take_chip(ConflictSide::Current, "merge-take-ours").into_any_element(),
            take_chip(ConflictSide::Incoming, "merge-take-theirs").into_any_element(),
            Button::new(
                "merge-mark-resolved",
                if narrow { "" } else { MARK_RESOLVED },
            )
            .when(narrow, |b| b.aria_label(MARK_RESOLVED).title(MARK_RESOLVED))
            .icon(IconName::Check)
            .disabled(!all_chosen)
            .when(all_chosen, Button::primary)
            .on_click(move |_, _, _| resolve_store.mark_resolved())
            .into_any_element(),
        ];
        let close_store = Arc::clone(&store);
        let corner = [
            IconButton::new("merge-close", IconName::Close, "Close merge tool")
                .title("Close (Esc)")
                .size(CLOSE_ICON)
                .color(t.muted)
                .on_click(move |_, _, _| {
                    close_store.update(|s| {
                        s.bottom = BottomPane::Diff;
                        true
                    });
                })
                .into_any_element(),
            hide_panel_button(&store, Panel::Bottom, &t).into_any_element(),
        ];
        let head = pane_head(&t)
            .id("merge-head")
            .relative()
            .child(self.width.probe(cx));
        let head = if narrow {
            // Two rows: what is merged with the corner's buttons, then the actions.
            head.flex_col()
                .items_stretch()
                .h_auto()
                .py(space::PX4)
                .gap(space::PX4)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::PX8)
                        .children(title)
                        .child(div().flex_1())
                        .children(corner),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(space::PX6)
                        .children(actions),
                )
        } else {
            head.children(title)
                .child(div().flex_1())
                .children(actions)
                .children(corner)
        };

        let shown = panes(s.show_base);
        let pane_row = div()
            .flex_1()
            .min_h_0()
            .flex()
            .border_b_1()
            .border_color(t.line)
            .children(
                shown
                    .into_iter()
                    .map(|p| pane(p, &self.blocks, mc, total, &store, &t)),
            );

        let out = merge_output(&self.blocks, mc, crate::panes::OURS, crate::panes::THEIRS);
        let output = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                pane_title(&t)
                    .child(
                        Icon::new(IconName::Edit)
                            .size(metrics::icon::BUTTON)
                            .color(t.accent),
                    )
                    .child(static_text("merge-output-title", "Output").font_weight(font::SEMIBOLD))
                    .child(static_text("merge-output-note", OUTPUT_NOTE).text_color(t.muted)),
            )
            .child(
                div()
                    .id("merge-result")
                    .role(Role::List)
                    .aria_label("Merge result")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        code(merge_scroll("merge-output"), &t)
                            .children(out.iter().enumerate().map(|(i, o)| output_line(i, o, &t))),
                    ),
            );

        div()
            .id("merge-tool")
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .child(head)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(pane_row)
                    .child(output),
            )
    }
}

/// A pane header (`.merge-pane-head`).
fn pane_title(t: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::PX8)
        .h(row::GROUP_HEAD)
        .px(space::PX12)
        .bg(t.surface)
        .border_b_1()
        .border_color(t.line)
        .text_size(font::CODE)
        .whitespace_nowrap()
        .overflow_hidden()
}

/// A code column that scrolls both ways (`.merge-code`: `overflow: auto`; long lines scroll
/// sideways).
fn merge_scroll(id: impl Into<gpui::ElementId>) -> Scrollable<gpui::Stateful<gpui::Div>> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .min_h_0()
        .overflow_scrollbar()
}

/// The text style of a code column (`.merge-code`).
fn code<E: gpui::Styled>(e: E, _t: &Theme) -> E {
    e.flex_1()
        .min_h_0()
        .py(space::PX6)
        .font_family(fonts::MONO)
        .text_size(font::CODE)
        .line_height(line_height::CODE)
}

/// One line of a pane (`.merge-line`). Empty lines keep their height.
fn merge_line(text: &str) -> gpui::Div {
    div()
        .h(line_height::CODE)
        .flex_none()
        .pl(space::PX14)
        .pr(space::PX12)
        .whitespace_nowrap()
        .child(text.to_owned())
}

/// One of the side panes (`.merge-pane`).
fn pane(
    p: Pane,
    blocks: &[MergeBlock],
    mc: &MergeChoices,
    total: usize,
    store: &Arc<AppStore>,
    t: &Theme,
) -> impl IntoElement {
    let color = pane_color(p, t);
    let mut conflict_no = 0;
    let body = blocks.iter().enumerate().map(|(bi, b)| -> AnyElement {
        let MergeBlock::Conflict { id, .. } = b else {
            return div()
                .flex()
                .flex_col()
                .children(p.lines(b).iter().map(|l| merge_line(l)))
                .into_any_element();
        };
        conflict_no += 1;
        let (bg, bar) = match p {
            Pane::Base => (t.surface, t.line2),
            Pane::Current => (t.ours_bg, color),
            Pane::Incoming => (t.theirs_bg, color),
        };
        let id = *id;
        let check = p.side().map(|side| {
            let store = Arc::clone(store);
            let el_id = check_id(side, id);
            let debug = el_id.clone();
            Checkbox::new(SharedString::from(el_id))
                .debug_selector(move || debug)
                .label(conflict_label(side, conflict_no, total))
                .checked(is_taken(mc, id, side))
                .on_click(move |_, _, _| {
                    store.update(|s| {
                        s.mc = toggled(&s.mc, id, side);
                        true
                    });
                })
                .gap(space::PX8)
                .px(space::PX10)
                .py(space::PX4)
                .font_family(fonts::SANS)
                .text_size(font::CODE)
                .text_color(t.muted)
        });
        div()
            .id(SharedString::from(format!("merge-{}-{bi}", p.as_str())))
            .flex()
            .flex_col()
            .my(space::PX4)
            .bg(bg)
            .border_l(CONFLICT_BAR)
            .border_color(bar)
            .children(check)
            .children(p.lines(b).iter().map(|l| merge_line(l)))
            .into_any_element()
    });
    let body: Vec<AnyElement> = body.collect();
    div()
        .id(SharedString::from(format!("merge-pane-{}", p.as_str())))
        .debug_selector(move || format!("merge-pane-{}", p.as_str()))
        .role(Role::Group)
        .aria_label(p.title())
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .border_r_1()
        .border_color(t.line)
        .child(
            pane_title(t)
                .child(div().flex_none().size(PANE_DOT).rounded_full().bg(color))
                .child(div().font_weight(font::SEMIBOLD).child(p.title()))
                .child(
                    div()
                        .font_family(fonts::MONO)
                        .text_size(font::LABEL)
                        .text_color(t.muted)
                        .child(p.sub()),
                ),
        )
        .child(
            code(
                merge_scroll(SharedString::from(format!("merge-code-{}", p.as_str()))),
                t,
            )
            .children(body),
        )
}

/// A line of the merged output: its number (none inside an unresolved conflict) and text, on
/// the accent tint when taken and the deletion tint inside a conflict.
fn output_line(i: usize, o: &OutputLine, t: &Theme) -> impl IntoElement {
    let bg = match o.kind {
        OutputKind::Taken => t.accent_soft,
        OutputKind::Context => palette::TRANSPARENT,
        OutputKind::Marker | OutputKind::Conflict => t.del_bg,
    };
    let fg = match o.kind {
        OutputKind::Marker => t.del,
        OutputKind::Conflict => t.muted,
        OutputKind::Context | OutputKind::Taken => t.text,
    };
    let number = o.n.map_or_else(String::new, |n| n.to_string());
    let label = match o.n {
        Some(n) => format!("Line {n}: {}", o.t),
        None => format!("Unresolved: {}", o.t),
    };
    div()
        .id(SharedString::from(format!("merge-out-{i}")))
        .debug_selector(move || format!("merge-out-{i}"))
        .role(Role::ListItem)
        .aria_label(label)
        .flex()
        .flex_none()
        .h(line_height::CODE)
        .bg(bg)
        .child(
            div()
                .flex_none()
                .w(diff_metrics::LINE_NUMBER_WIDTH)
                .pr(OUTPUT_NUMBER_PADDING)
                .text_right()
                .text_color(t.faint)
                .child(number),
        )
        .child(div().whitespace_nowrap().text_color(fg).child(o.t.clone()))
}
