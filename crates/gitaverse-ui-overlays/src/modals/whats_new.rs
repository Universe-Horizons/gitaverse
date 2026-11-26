//! "What's new in Gitaverse" (Rust addition, F-148): the release notes added or changed since the
//! user last closed it, after an update (or from the palette), in plain words.
//!
//! A large dialog (720 px wide, as tall as its list up to 760 px or what the window allows):
//! the title with a close button in its corner ("Close what's new"), a line saying which notes
//! these are, the scrolling list with a scrollbar, and a "Close" button. Each opening starts at
//! the top of the list. The notes are grouped by kind, always New, Improved, Fixed; each group
//! is a heading and a list named by it. Each note is a row: a decorative icon tile, its title
//! (semibold, followed by an "Updated" chip when it changed since it was last seen), one or two
//! sentences (a bold shortcut written as this platform writes it), and a link-style button
//! saying where it goes ("See all shortcuts", [`ShowMe::label`]) when the note's action can run
//! right now (it closes the dialog as Close does, then opens the feature). The row is a list
//! item named by its title and text ("Updated: " first when it changed).
//!
//! Tab cycles the corner X, each note's button in list order and Close; when one takes the
//! focus the list scrolls so its whole note shows. Up and Down scroll by a line, Page Up and
//! Page Down by a page, Home and End to the ends, wherever the focus is in the dialog; Enter
//! closes when the focus is on the dialog itself (on a note's button, Enter or Space runs it);
//! Escape closes as in every dialog.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::{
    AppState, AppStore, InlineStyle, NoteKind, ReleaseNote, ShowMe, ShownEntry, ShownGroup,
    WHATS_NEW_TITLE, WhatsNewMode, inline_runs,
};
use gitaverse_ui_theme::metrics::{font, line_height, overlay, radius, space};
use gitaverse_ui_theme::widgets::{Button, eyebrow_heading, key_label_for};
use gitaverse_ui_theme::{Icon, IconName, Theme, theme};
use gpui::{
    AnyElement, Bounds, Context, FocusHandle, FontWeight, HighlightStyle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement, Pixels, Rgba, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, StyledText, Window, div, point,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::scroll::ScrollableElement as _;

use super::Modals;
use super::dialogs::{close_x, modal_body};
use crate::metrics::dialog;
use crate::widgets::{modal_actions, modal_text, modal_title};

/// The accessible name of the scrolling list of changes.
pub const WHATS_NEW_LIST: &str = "Changes";
/// What the dialog says when the build has no release notes.
pub const NO_NOTES_TEXT: &str = "This build has no release notes.";
/// How far the list scrolls past a revealed note, so the focus ring around its button shows.
const REVEAL_MARGIN: Pixels = space::PX8;

/// The bounds of each note's row, per group, from the last frame (the reveal reads them).
pub(super) type EntryBounds = Rc<RefCell<Vec<Vec<Bounds<Pixels>>>>>;

/// The line under the title: which notes the dialog lists.
pub fn whats_new_subtitle(mode: WhatsNewMode) -> &'static str {
    match mode {
        WhatsNewMode::New => "Since you last opened Gitaverse",
        WhatsNewMode::Latest => "Latest changes",
        WhatsNewMode::LastShown => "From your last update",
    }
}

/// A bold run that names a shortcut (`Ctrl+P`, `Shift+Tab`, `Alt+Enter`).
fn is_shortcut(s: &str) -> bool {
    ["Ctrl+", "Shift+", "Alt+"].iter().any(|m| s.starts_with(m))
}

/// A note's plain text and styled runs ([`inline_runs`]) as `mac` or another platform writes
/// them: on macOS each bold shortcut goes through [`key_label_for`] (`**Ctrl+Shift+D**` reads
/// `⇧⌘D`), since the app's keys answer to Command there; elsewhere the text is unchanged.
pub fn note_runs_for(text: &str, mac: bool) -> (String, Vec<(Range<usize>, InlineStyle)>) {
    let (plain, runs) = inline_runs(text);
    if !mac {
        return (plain, runs);
    }
    let mut out = String::with_capacity(plain.len());
    let mut styled = Vec::with_capacity(runs.len());
    let mut at = 0;
    for (range, style) in runs {
        out.push_str(plain.get(at..range.start).unwrap_or_default());
        let part = plain.get(range.clone()).unwrap_or_default();
        let start = out.len();
        if style == InlineStyle::Strong && is_shortcut(part) {
            out.push_str(&key_label_for(part, true));
        } else {
            out.push_str(part);
        }
        styled.push((start..out.len(), style));
        at = range.end;
    }
    out.push_str(plain.get(at..).unwrap_or_default());
    (out, styled)
}

/// [`note_runs_for`] on this platform.
fn note_runs(text: &str) -> (String, Vec<(Range<usize>, InlineStyle)>) {
    note_runs_for(text, cfg!(target_os = "macos"))
}

/// The accessible name of a note: `[Updated: ]<title>. <plain text>` (a plain space after a
/// title that already ends in `.`, `!` or `?`), its shortcuts as this platform writes them.
pub fn whats_new_item_name(e: &ShownEntry) -> String {
    let title = e.note.title.trim();
    let plain = note_runs(&e.note.text).0;
    let joiner = if title.ends_with(['.', '!', '?']) {
        " "
    } else {
        ". "
    };
    let name = if plain.is_empty() {
        title.to_owned()
    } else {
        format!("{title}{joiner}{plain}")
    };
    if e.updated {
        format!("Updated: {name}")
    } else {
        name
    }
}

/// The accessible name of a note's button: its label, which says where it goes, then the note
/// it belongs to (`See all shortcuts: The shortcuts sheet is readable`).
pub fn show_me_name(action: ShowMe, note: &ReleaseNote) -> String {
    format!("{}: {}", action.label(), note.title.trim())
}

/// The glyph and tile colours of a kind's icon: New the accent on the soft accent, Improved the
/// added green on its background, Fixed the muted text on the surface (each 4.5:1 or more on
/// the dialog in every theme; the heading carries the kind as text).
pub(super) fn kind_tone(kind: NoteKind, t: &Theme) -> (Rgba, Rgba) {
    match kind {
        NoteKind::New => (t.accent, t.accent_soft),
        NoteKind::Improved => (t.add, t.add_bg),
        NoteKind::Fixed => (t.muted, t.surface),
    }
}

/// A note's text as styled text: semibold for `**strong**` (button names and keys, shortcuts as
/// this platform writes them), the keyword colour on the soft accent for a stray `` `code` ``;
/// it wraps as one run.
fn notes_text(text: &str, t: &Theme) -> StyledText {
    let (plain, runs) = note_runs(text);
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
fn line_step() -> Pixels {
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
        "home" => px(0.0),
        "end" => -max,
        "enter" if dialog_focus.is_focused(window) => {
            store.close_modal();
            return true;
        }
        _ => return false,
    };
    let y = y.min(px(0.0)).max(-max);
    scroll.set_offset(point(offset.x, y));
    window.refresh();
    true
}

/// Scrolls the list so the whole of `entry` and [`REVEAL_MARGIN`] around it show (its top when
/// it is taller than the list).
fn reveal(scroll: &ScrollHandle, entry: Bounds<Pixels>, window: &mut Window) {
    let viewport = scroll.bounds();
    let entry = entry.dilate(REVEAL_MARGIN);
    let offset = scroll.offset();
    let max = scroll.max_offset().y;
    let y = if entry.top() < viewport.top() || entry.size.height > viewport.size.height {
        offset.y + (viewport.top() - entry.top())
    } else if entry.bottom() > viewport.bottom() {
        offset.y - (entry.bottom() - viewport.bottom())
    } else {
        return;
    };
    let y = y.min(px(0.0)).max(-max);
    if y != offset.y {
        scroll.set_offset(point(offset.x, y));
        window.refresh();
    }
}

/// The "Updated" chip after a changed note's title.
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

/// What a row needs besides its note.
struct Row<'a> {
    g: usize,
    i: usize,
    size: usize,
    store: &'a Arc<AppStore>,
    /// What its button opens and the button's focus handle, when it shows one.
    show: Option<(ShowMe, FocusHandle)>,
}

fn entry(row: Row<'_>, e: &ShownEntry, t: &Theme) -> AnyElement {
    let Row {
        g,
        i,
        size,
        store,
        show,
    } = row;
    let (glyph, tile) = kind_tone(e.note.kind, t);
    let icon = e
        .note
        .icon
        .as_deref()
        .and_then(IconName::from_name)
        .or_else(|| IconName::from_name(e.note.kind.default_icon()))
        .unwrap_or(IconName::Info);
    let show_me = show.map(|(action, handle)| {
        let store = Arc::clone(store);
        Button::new(
            SharedString::from(format!("whats-new-show-{g}-{i}")),
            action.label(),
        )
        .link()
        .small()
        .aria_label(show_me_name(action, &e.note))
        .track_focus(&handle)
        .on_click(move |_, _, _| store.whats_new_show_me(action))
    });
    let id = format!("whats-new-item-{g}-{i}");
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .role(Role::ListItem)
        .aria_label(whats_new_item_name(e))
        .aria_position_in_set(i + 1)
        .aria_size_of_set(size)
        .flex()
        .items_start()
        .gap(space::PX12)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(dialog::WHATS_NEW_ICON_TILE)
                .rounded(radius::SM)
                .bg(tile)
                .child(Icon::new(icon).size(dialog::WHATS_NEW_ICON).color(glyph)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_start()
                .gap(space::PX2)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(space::PX8)
                        .text_color(t.text)
                        .font_weight(font::SEMIBOLD)
                        .child(e.note.title.clone())
                        .when(e.updated, |d| d.child(updated_chip(t))),
                )
                .child(
                    div()
                        .w_full()
                        .text_color(t.text)
                        .child(notes_text(&e.note.text, t)),
                )
                .children(show_me),
        )
        .into_any_element()
}

/// One group: its heading and the list of its notes, whose rows' bounds go to `bounds[g]`.
fn group(
    g: usize,
    group: &ShownGroup,
    store: &Arc<AppStore>,
    shows: &mut impl Iterator<Item = Option<(ShowMe, FocusHandle)>>,
    bounds: &EntryBounds,
    t: &Theme,
) -> AnyElement {
    let size = group.entries.len();
    let rows: Vec<AnyElement> = group
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let row = Row {
                g,
                i,
                size,
                store,
                show: shows.next().flatten(),
            };
            entry(row, e, t)
        })
        .collect();
    let bounds = Rc::clone(bounds);
    div()
        .id(SharedString::from(format!("whats-new-group-{g}")))
        .flex()
        .flex_col()
        .gap(space::PX8)
        .child(eyebrow_heading(
            SharedString::from(format!("whats-new-heading-{g}")),
            group.heading,
            t,
        ))
        .child(
            div()
                .on_children_prepainted(move |rows, _, _| {
                    let mut all = bounds.borrow_mut();
                    if all.len() <= g {
                        all.resize(g + 1, Vec::new());
                    }
                    if let Some(slot) = all.get_mut(g) {
                        *slot = rows;
                    }
                })
                .id(SharedString::from(format!("whats-new-list-{g}")))
                .role(Role::List)
                .aria_label(group.heading)
                .aria_size_of_set(size)
                .flex()
                .flex_col()
                .gap(space::PX16)
                .children(rows),
        )
        .into_any_element()
}

impl Modals {
    /// The "What's new in Gitaverse" dialog.
    pub(super) fn whats_new_dialog(
        &mut self,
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
        // The notes whose button can act now, in list order, each with a focus handle.
        let actions: Vec<Option<ShowMe>> = view
            .groups
            .iter()
            .flat_map(|g| g.entries.iter())
            .map(|e| e.note.show.filter(|a| a.available(s)))
            .collect();
        let slots: Vec<(usize, usize)> = view
            .groups
            .iter()
            .enumerate()
            .flat_map(|(g, gr)| (0..gr.entries.len()).map(move |i| (g, i)))
            .zip(&actions)
            .filter_map(|(at, a)| a.map(|_| at))
            .collect();
        while self.whats_new_show_focus.len() < slots.len() {
            self.whats_new_show_focus
                .push(cx.focus_handle().tab_index(0).tab_stop(true));
        }
        let mut handles = self.whats_new_show_focus.iter().cloned();
        let mut shows = actions
            .into_iter()
            .map(|a| a.and_then(|a| handles.next().map(|h| (a, h))))
            .collect::<Vec<_>>()
            .into_iter();
        let bounds = Rc::clone(&self.whats_new_entry_bounds);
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
                    .map(|(g, gr)| group(g, gr, store, &mut shows, &bounds, &t)),
            );
        // The scrollbar is drawn over the list's right edge, from its scroll handle.
        let list = div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .child(list)
            .vertical_scrollbar(&self.whats_new_scroll);
        // A note's button that just took the focus (Tab) scrolls into view.
        let focused = self
            .whats_new_show_focus
            .iter()
            .take(slots.len())
            .position(|h| h.is_focused(window));
        if focused != self.whats_new_focused {
            self.whats_new_focused = focused;
            let at = focused.and_then(|k| slots.get(k)).and_then(|(g, i)| {
                self.whats_new_entry_bounds
                    .borrow()
                    .get(*g)
                    .and_then(|rows| rows.get(*i))
                    .copied()
            });
            if let Some(entry) = at {
                reveal(&self.whats_new_scroll, entry, window);
            }
        }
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
