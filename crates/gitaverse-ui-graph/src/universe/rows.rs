//! A row of the history: the time, the author's avatar, the summary, the names and the changes.
//! What stands beside them, the lanes, is painted over the rows ([`crate::paint`]).

use std::sync::Arc;

use gitaverse_ui_model::history::geometry::{Cell, HistoryLayout};
use gitaverse_ui_model::keyboard::ACTIVATES_ON_ENTER;
use gitaverse_ui_model::{AppState, AppStore};
use gitaverse_ui_theme::metrics::{font, space};
use gitaverse_ui_theme::widgets::{FocusRing as _, tooltip};
use gitaverse_ui_theme::{Avatar, Theme, fonts};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, HighlightStyle, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, div,
};

use super::{Universe, pills};
use crate::metrics::rows as rm;
use crate::paint::pxf;
use crate::plan::{NOTE_GAP, RowKind, RowPlan, StarStat};

/// The part of a row that `cell` describes.
fn part(cell: Cell) -> Div {
    div()
        .absolute()
        .left(pxf(cell.x))
        .w(pxf(cell.width))
        .top_0()
        .h_full()
        .flex()
        .items_center()
        .whitespace_nowrap()
}

/// One row.
pub(crate) fn row(
    view: &Universe,
    row: &RowPlan,
    layout: &HistoryLayout,
    s: &AppState,
    t: &Theme,
    cx: &Context<'_, Universe>,
) -> AnyElement {
    let name = match &row.kind {
        RowKind::Wip => "row-wip".to_owned(),
        RowKind::Stash(i) => format!("row-stash-{i}"),
        RowKind::Commit(id) => format!("row-{id}"),
    };
    let (click, menu) = (row.kind.clone(), row.kind.clone());
    let stash = row.label.clone();
    let selector = name.clone();
    let text = div()
        .absolute()
        .size_full()
        .opacity(row.opacity)
        .children(layout.time.map(|cell| time(row, cell, t)))
        .children(author(row, layout))
        .child(summary(row, layout, t))
        .child(pills::names(view, row, layout, s, t, cx))
        .children(layout.changes.map(|cell| changes(row, cell, t)));
    div()
        .id(ElementId::Name(name.into()))
        .debug_selector(move || selector)
        // One item of the list "Commit graph" (§15.5); the picked one is its active descendant,
        // so a screen reader follows it while the list has the focus.
        .role(Role::ListItem)
        .aria_label(row.label.clone())
        .aria_description(row.description.clone())
        .aria_selected(row.selected)
        .aria_position_in_set(row.index)
        .when(
            row.selected,
            gpui::StatefulInteractiveElement::aria_active_descendant,
        )
        .absolute()
        .left_0()
        .right_0()
        .top(pxf(row.top))
        .h(pxf(layout.row))
        .cursor_pointer()
        .map(|d| match row.band {
            Some(band) => d.bg(band),
            None => d.hover(|d| d.bg(t.surface)),
        })
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            if this.click_was_pan() {
                return;
            }
            this.hide_tip(cx);
            match &click {
                RowKind::Wip => this.app(cx).select_wip(),
                RowKind::Stash(i) => this.offer_stash(*i, stash.clone(), cx),
                RowKind::Commit(id) => this.app(cx).select(id),
            }
        }))
        .when_some(
            match menu {
                RowKind::Commit(id) => Some(id),
                _ => None,
            },
            |d, id| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.open_commit_menu(&id, ev.position, cx);
                    }),
                )
            },
        )
        .when(row.selected, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .w(rm::PICKED_BAR)
                    .bg(row.color),
            )
        })
        .when(row.time.starts_day, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top_0()
                    .h(space::PX1)
                    .bg(t.line),
            )
        })
        .child(text)
        .into_any_element()
}

fn time(row: &RowPlan, cell: Cell, t: &Theme) -> AnyElement {
    let (color, weight) = if row.time.is_day {
        (t.text, font::SEMIBOLD)
    } else {
        (t.muted, font::MEDIUM)
    };
    let body = part(cell)
        .font_family(fonts::MONO)
        .font_weight(weight)
        .text_size(font::CAPTION)
        .text_color(color)
        .child(row.time.text.clone());
    if row.date.is_empty() {
        return body.into_any_element();
    }
    body.id(("time", row.index))
        .tooltip(tooltip(row.date.clone()))
        .into_any_element()
}

fn author(row: &RowPlan, layout: &HistoryLayout) -> Option<AnyElement> {
    let (cell, author) = (layout.author?, row.author.as_ref()?);
    let avatar = Avatar::new(author.initials.clone(), author.color)
        .size(rm::AVATAR)
        .font_size(rm::AVATAR_FONT);
    Some(
        part(cell)
            .id(("author", row.index))
            .tooltip(tooltip(author.name.clone()))
            .child(avatar)
            .into_any_element(),
    )
}

fn summary(row: &RowPlan, layout: &HistoryLayout, t: &Theme) -> AnyElement {
    let title = row.kind == RowKind::Wip;
    let whole = SharedString::from(row.summary.clone());
    part(Cell {
        x: layout.text.x,
        width: row.summary_width,
    })
    .gap(pxf(NOTE_GAP))
    .text_size(font::BODY)
    .text_color(if row.muted { t.muted } else { t.text })
    .child(
        div()
            .id(("summary", row.index))
            .truncate()
            .map(|d| {
                if title {
                    d.flex_none().font_weight(font::SEMIBOLD)
                } else {
                    d.min_w_0()
                }
            })
            .when(row.summary_cut, |d| d.tooltip(tooltip(whole.clone())))
            .child(whole.clone()),
    )
    .children(row.note.clone().map(|note| {
        div()
            .min_w_0()
            .truncate()
            .font_family(fonts::MONO)
            .text_size(font::CAPTION)
            .text_color(t.muted)
            .child(note)
    }))
    .into_any_element()
}

fn changes(row: &RowPlan, cell: Cell, t: &Theme) -> AnyElement {
    let muted = |text: SharedString| (StyledText::new(text), t.muted);
    let (text, color) = match &row.stat {
        _ if matches!(row.kind, RowKind::Stash(_)) => muted("stash".into()),
        StarStat::Merge => muted("merge".into()),
        StarStat::Files(files) => muted(files.clone().into()),
        StarStat::Empty => muted("".into()),
        StarStat::Churn { add, del } => {
            let text = format!("{add} {del}");
            let style = |color: gpui::Rgba| HighlightStyle {
                color: Some(color.into()),
                ..HighlightStyle::default()
            };
            let text = StyledText::new(text.clone()).with_highlights(vec![
                (0..add.len(), style(t.add)),
                (add.len() + 1..text.len(), style(t.del)),
            ]);
            (text, t.text)
        }
    };
    part(cell)
        .justify_end()
        .font_family(fonts::MONO)
        .font_weight(font::MEDIUM)
        .text_size(font::CAPTION)
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// The last row while older commits can be loaded.
pub(crate) fn older_row(
    top: f64,
    layout: &HistoryLayout,
    app: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let app = Arc::clone(app);
    div()
        .id("load-older")
        .debug_selector(|| "load-older".to_owned())
        .role(Role::Button)
        .aria_label("Load older commits")
        .absolute()
        .left_0()
        .right_0()
        .top(pxf(top))
        .h(pxf(layout.row))
        .flex()
        .items_center()
        .pl(pxf(layout.text.x))
        .text_size(font::BODY)
        .text_color(t.accent)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|d| d.bg(t.surface))
        .key_context(ACTIVATES_ON_ENTER)
        .tab_index(0)
        .focus_ring(t)
        .child("Load older commits")
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, _| app.load_more())
        .into_any_element()
}
