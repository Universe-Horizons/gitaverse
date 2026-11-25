//! "What's new in Gitaverse" (Rust addition, F-148): the changelog entries added or changed
//! since the user last closed it, after an update (or from the palette).
//!
//! A large dialog (720 px wide, as tall as its list up to 760 px or what the window allows):
//! the title with a close button in its corner ("Close what's new"), a line saying which entries
//! these are, the scrolling list grouped by heading ("Added", "Fixed") with a scrollbar, and a
//! "Close" button. Each opening starts at the top of the list. Each group is a
//! heading and a list named by it; each entry a list item named by its text ("Updated: "
//! first when it changed since it was last seen), its nested bullets and paragraphs below.
//! Up and Down scroll by a line, Page Up and Page Down by a page, Home and End to the ends;
//! Enter closes when the focus is on the dialog itself; Escape closes as in every dialog.

use std::sync::Arc;

use gitaverse_ui_model::{
    AppState, AppStore, InlineStyle, NotesDetail, ShownEntry, ShownGroup, WHATS_NEW_TITLE,
    WhatsNewMode, inline_runs,
};
use gitaverse_ui_theme::metrics::{font, line_height, overlay, radius, space};
use gitaverse_ui_theme::widgets::{Button, eyebrow_heading};
use gitaverse_ui_theme::{Theme, theme};
use gpui::{
    AnyElement, Context, FocusHandle, FontWeight, HighlightStyle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, StyledText, Window, div, point,
    prelude::FluentBuilder as _, relative,
};
use gpui_component::scroll::ScrollableElement as _;

use super::Modals;
use super::dialogs::{close_x, modal_body};
use crate::metrics::dialog;
use crate::widgets::{modal_actions, modal_text, modal_title};

/// The accessible name of the scrolling list of changes.
pub const WHATS_NEW_LIST: &str = "Changes";
/// What the dialog says when the build has no changelog.
pub const NO_NOTES_TEXT: &str = "This build has no release notes.";

/// The line under the title: which entries the dialog lists.
pub fn whats_new_subtitle(mode: WhatsNewMode) -> &'static str {
    match mode {
        WhatsNewMode::New => "Since you last opened Gitaverse",
        WhatsNewMode::Latest => "Latest changes",
        WhatsNewMode::LastShown => "From your last update",
    }
}

/// The accessible name of an entry: its plain text, `Updated: ` first when it changed.
pub fn whats_new_item_name(e: &ShownEntry) -> String {
    let plain = inline_runs(&e.entry.text).0;
    if e.updated {
        format!("Updated: {plain}")
    } else {
        plain
    }
}

/// An entry's inline markdown as styled text: bold for `**strong**`, the keyword colour on the
/// soft accent for `` `code` `` (the `code` token matches the dialog's `raised` background in
/// the light theme and nearly so in high contrast); it wraps as one run.
fn notes_text(text: &str, t: &Theme) -> StyledText {
    let (plain, runs) = inline_runs(text);
    let highlights = runs
        .into_iter()
        .map(|(range, style)| {
            let style = match style {
                InlineStyle::Strong => HighlightStyle {
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..HighlightStyle::default()
                },
                InlineStyle::Code => HighlightStyle {
                    background_color: Some(t.accent_soft.into()),
                    color: Some(t.kw.into()),
                    ..HighlightStyle::default()
                },
            };
            (range, style)
        })
        .collect::<Vec<_>>();
    StyledText::new(plain).with_highlights(highlights)
}

/// One line step of the arrow keys.
fn line_step() -> gpui::Pixels {
    dialog::WHATS_NEW_LINE_STEP
}

/// Scrolls the list for a key; returns whether the key was one of its keys.
pub(super) fn whats_new_key(
    scroll: &ScrollHandle,
    dialog_focus: &FocusHandle,
    store: &AppStore,
    event: &KeyDownEvent,
    window: &mut Window,
) -> bool {
    let m = &event.keystroke.modifiers;
    if m.control || m.alt || m.platform || m.shift {
        return false;
    }
    let offset = scroll.offset();
    let max = scroll.max_offset().y;
    let page = scroll.bounds().size.height.max(line_step());
    let y = match event.keystroke.key.as_str() {
        "up" => offset.y + line_step(),
        "down" => offset.y - line_step(),
        "pageup" => offset.y + page,
        "pagedown" => offset.y - page,
        "home" => gpui::px(0.0),
        "end" => -max,
        "enter" if dialog_focus.is_focused(window) => {
            store.close_modal();
            return true;
        }
        _ => return false,
    };
    let y = y.min(gpui::px(0.0)).max(-max);
    scroll.set_offset(point(offset.x, y));
    window.refresh();
    true
}

fn detail(id: SharedString, d: &NotesDetail, t: &Theme) -> AnyElement {
    match d {
        NotesDetail::Bullet { depth, text } => div()
            .id(id)
            .flex()
            .gap(space::PX6)
            .pl(dialog::WHATS_NEW_INDENT * f32::from(*depth))
            .child(div().flex_none().text_color(t.muted).child("•"))
            .child(div().flex_1().min_w_0().child(notes_text(text, t)))
            .into_any_element(),
        NotesDetail::Paragraph(text) => div()
            .id(id)
            .pl(dialog::WHATS_NEW_INDENT)
            .child(notes_text(text, t))
            .into_any_element(),
    }
}

fn entry(g: usize, i: usize, size: usize, e: &ShownEntry, t: &Theme) -> AnyElement {
    let id = SharedString::from(format!("whats-new-item-{g}-{i}"));
    div()
        .id(id.clone())
        .role(Role::ListItem)
        .aria_label(whats_new_item_name(e))
        .aria_position_in_set(i + 1)
        .aria_size_of_set(size)
        .flex()
        .flex_col()
        .gap(space::PX4)
        .child(
            div()
                .flex()
                .items_start()
                .gap(space::PX8)
                .child(div().flex_none().text_color(t.muted).child("•"))
                .when(e.updated, |d| d.child(updated_chip(t)))
                .child(div().flex_1().min_w_0().child(notes_text(&e.entry.text, t))),
        )
        .children(
            e.entry
                .details
                .iter()
                .enumerate()
                .map(|(k, d)| detail(SharedString::from(format!("{id}-{k}")), d, t)),
        )
        .into_any_element()
}

/// The "Updated" chip before a changed entry's text.
fn updated_chip(t: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .px(space::PX6)
        .rounded(radius::XS)
        .bg(t.accent_soft)
        .text_color(t.accent)
        .text_size(font::CAPTION)
        .font_weight(font::SEMIBOLD)
        .child("Updated")
}

fn group(g: usize, group: &ShownGroup, t: &Theme) -> AnyElement {
    let size = group.entries.len();
    div()
        .id(SharedString::from(format!("whats-new-group-{g}")))
        .flex()
        .flex_col()
        .gap(space::PX8)
        .child(eyebrow_heading(
            SharedString::from(format!("whats-new-heading-{g}")),
            &group.heading,
            t,
        ))
        .child(
            div()
                .id(SharedString::from(format!("whats-new-list-{g}")))
                .role(Role::List)
                .aria_label(group.heading.clone())
                .aria_size_of_set(size)
                .flex()
                .flex_col()
                .gap(space::PX10)
                .children(
                    group
                        .entries
                        .iter()
                        .enumerate()
                        .map(|(i, e)| entry(g, i, size, e, t)),
                ),
        )
        .into_any_element()
}

impl Modals {
    /// The "What's new in Gitaverse" dialog.
    pub(super) fn whats_new_dialog(
        &self,
        s: &AppState,
        store: &Arc<AppStore>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let Some(view) = s.whats_new.view.clone() else {
            return div().into_any_element();
        };
        let height = (window.viewport_size().height - overlay::MODAL_MARGIN * 2.0)
            .min(dialog::WHATS_NEW_MAX_HEIGHT);
        let subtitle = if s.whats_new.empty_notes || view.is_empty() {
            NO_NOTES_TEXT
        } else {
            whats_new_subtitle(view.mode)
        };
        let close = Arc::clone(store);
        let list = div()
            .id("whats-new-list")
            .debug_selector(|| "whats-new-list".to_owned())
            .role(Role::Region)
            .aria_label(WHATS_NEW_LIST)
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.whats_new_scroll)
            .flex()
            .flex_col()
            .gap(space::PX20)
            .pr(space::PX8)
            .text_size(font::BODY)
            .line_height(relative(line_height::PROSE))
            .children(
                view.groups
                    .iter()
                    .enumerate()
                    .map(|(g, gr)| group(g, gr, &t)),
            );
        // The scrollbar is drawn over the list's right edge, from its scroll handle.
        let list = div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .child(list)
            .vertical_scrollbar(&self.whats_new_scroll);
        modal_body(dialog::WHATS_NEW)
            .max_h(height)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(modal_title(WHATS_NEW_TITLE).flex_1())
                    .child(close_x(store, "what's new", t.muted)),
            )
            .child(modal_text("whats-new-subtitle", subtitle, &t).child(subtitle))
            .child(list)
            .child(
                modal_actions().flex_none().child(
                    Button::new("whats-new-close", "Close")
                        .medium()
                        .primary()
                        .on_click(move |_, _, _| close.close_modal()),
                ),
            )
            .into_any_element()
    }

    /// The list's scroll position (tests read it).
    pub fn whats_new_scroll(&self) -> ScrollHandle {
        self.whats_new_scroll.clone()
    }
}
