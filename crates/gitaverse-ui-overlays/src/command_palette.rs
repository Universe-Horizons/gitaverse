//! Ctrl+P: fuzzy search over commands, settings, branches, files and repositories (TS
//! `components/overlays/CommandPalette.tsx`). Rust addition: Ctrl+G opens it as **Go to
//! branch…** ([`PaletteMode::Branches`]): branches, remote branches, tags and merged work.
//!
//! The entries and their order come from the view model (`palette_results`, the fuzzy finder
//! of `model/fuzzy.ts`); [`palette_rows`] adds the section headers. The query field keeps focus
//! (a combo box); the highlighted entry is the list's active descendant. Up and Down move the
//! highlight, Enter runs it, Escape or a click outside closes the palette (the window's keyboard
//! map).

use std::sync::Arc;

use gitaverse_ui_model::{AppStore, PaletteItem, PaletteMode, palette_results};
use gitaverse_ui_theme::metrics::{font, overlay, radius, row, space};
use gitaverse_ui_theme::widgets::{bare_input, kbd, static_text};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, fonts, palette as colors, theme};
use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role,
    StatefulInteractiveElement, Styled, Subscription, Window, anchored, deferred, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, InputState, MoveDown, MoveUp};

use crate::focus::{FocusKeeper, trap_tab};
use crate::keys::dispatch_key;
use crate::metrics::palette as m;

/// The query field's accessible name and placeholder.
pub const PALETTE_QUERY: &str = "Type a command, branch, file or setting";

/// The query field's accessible name and placeholder in Go to branch.
pub const BRANCH_QUERY: &str = "Go to a branch, tag or merged work";

/// The query's name and placeholder and the dialog's name for a palette mode.
pub fn palette_names(mode: PaletteMode) -> (&'static str, &'static str) {
    match mode {
        PaletteMode::Commands => (PALETTE_QUERY, "Command palette"),
        PaletteMode::Branches => (BRANCH_QUERY, "Go to branch"),
    }
}

/// The icon of a palette section (TS `SECTION_ICONS`; `bolt` for any other section).
pub fn section_icon(section: &str) -> IconName {
    match section {
        "Settings" => IconName::Tune,
        "Branches" => IconName::ForkRight,
        "Remote branches" => IconName::Cloud,
        "Tags" => IconName::Sell,
        "Merged work" => IconName::CallMerge,
        "Files" => IconName::Description,
        "Repositories" => IconName::FolderOpen,
        "Worktrees" => IconName::AccountTree,
        "Profiles" => IconName::Person,
        _ => IconName::Bolt,
    }
}

/// A row of the palette's list: the entry, the section header shown above it (the first entry
/// of each section), and whether it is highlighted.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteRow {
    /// The entry.
    pub item: PaletteItem,
    /// Its index in the results (`AppState::p_idx` counts these).
    pub index: usize,
    /// The section header to show above it.
    pub header: Option<String>,
    /// Highlighted (`aria-selected`).
    pub active: bool,
}

/// The rows of the list for `items` with `p_idx` highlighted (TS: a header when the section
/// differs from the previous entry's).
pub fn palette_rows(items: Vec<PaletteItem>, p_idx: usize) -> Vec<PaletteRow> {
    let mut prev: Option<String> = None;
    items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let header =
                (prev.as_deref() != Some(item.section.as_str())).then(|| item.section.clone());
            prev = Some(item.section.clone());
            PaletteRow {
                active: index == p_idx,
                index,
                header,
                item,
            }
        })
        .collect()
}

/// The command palette (TS `CommandPalette`), shown while `AppState::palette` is set.
pub struct CommandPalette {
    store: Entity<StoreHandle>,
    query: Entity<InputState>,
    /// The palette's box: Tab stays inside it ([`trap_tab`]).
    trap: FocusHandle,
    keeper: FocusKeeper,
    /// The mode the query's placeholder was last set for.
    mode: PaletteMode,
    _query_changes: Subscription,
}

impl CommandPalette {
    /// The palette over the store.
    pub fn new(
        store: Entity<StoreHandle>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(PALETTE_QUERY));
        let handle = store.clone();
        let subscription = cx.subscribe_in(&query, window, move |_, input, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                let pq = input.read(cx).value().to_string();
                handle.read(cx).store().update(|s| {
                    if s.pq == pq {
                        return false;
                    }
                    s.pq = pq;
                    s.p_idx = 0;
                    true
                });
            }
        });
        Self {
            store,
            query,
            trap: cx.focus_handle(),
            keeper: FocusKeeper::new(),
            mode: PaletteMode::Commands,
            _query_changes: subscription,
        }
    }

    /// The palette's box, inside which Tab keeps focus (tests check it does).
    pub fn trap_handle(&self) -> FocusHandle {
        self.trap.clone()
    }

    /// The query field (tests type into it).
    pub fn query_input(&self) -> &Entity<InputState> {
        &self.query
    }
}

impl Focusable for CommandPalette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query.read(cx).focus_handle(cx)
    }
}

/// Moves the highlight by one entry, within the results (TS `ArrowDown`/`ArrowUp`).
fn step(store: &AppStore, down: bool) {
    let last = palette_results(store).len().saturating_sub(1);
    store.update(|s| {
        s.p_idx = if down {
            last.min(s.p_idx + 1)
        } else {
            s.p_idx.saturating_sub(1)
        };
        true
    });
}

impl Render for CommandPalette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        let target = self.query.read(cx).focus_handle(cx);
        self.keeper
            .sync(s.palette.then_some("palette"), &target, window, cx);
        if !s.palette {
            return div().into_any_element();
        }
        let store = Arc::clone(self.store.read(cx).store());
        if self.query.read(cx).value().as_ref() != s.pq {
            let pq = s.pq.clone();
            self.query
                .update(cx, |input, cx| input.set_value(pq, window, cx));
        }
        let (query_name, dialog_name) = palette_names(s.palette_mode);
        if self.mode != s.palette_mode {
            self.mode = s.palette_mode;
            self.query.update(cx, |input, cx| {
                input.set_placeholder(query_name, window, cx);
            });
        }
        let t = *theme(cx);
        let viewport = window.viewport_size();
        let items = palette_results(&store);
        let empty = items.is_empty();
        let rows: Vec<AnyElement> = palette_rows(items, s.p_idx)
            .into_iter()
            .map(|r| palette_row(r, &store, &t))
            .collect();
        let width = overlay::PALETTE_WIDTH.resolve(viewport.width);
        let close = Arc::clone(&store);
        let keys = Arc::clone(&store);
        let up = Arc::clone(&store);
        let down = Arc::clone(&store);
        deferred(
            anchored().position(point(px(0.0), px(0.0))).child(
                div()
                    .id("palette-backdrop")
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .justify_center()
                    .pt(viewport.height * overlay::PALETTE_TOP)
                    .bg(colors::PALETTE_BACKDROP)
                    .occlude()
                    .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        close.update(|s| {
                            s.palette = false;
                            s.palette_mode = PaletteMode::Commands;
                            true
                        });
                    })
                    .child(trap_tab(
                        div()
                            .id("palette")
                            .debug_selector(|| "palette".to_owned())
                            .track_focus(&self.trap)
                            .role(Role::Dialog)
                            .aria_label(dialog_name)
                            .w(width)
                            .max_h(viewport.height * overlay::PALETTE_MAX_HEIGHT)
                            .flex()
                            .flex_col()
                            .self_start()
                            .bg(t.raised)
                            .border_1()
                            .border_color(t.line2)
                            .rounded(radius::DIALOG)
                            .shadow(t.shadow())
                            .overflow_hidden()
                            .text_color(t.text)
                            .font_family(fonts::SANS)
                            .occlude()
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .capture_action(move |_: &MoveUp, _, cx| {
                                step(&up, false);
                                cx.stop_propagation();
                            })
                            .capture_action(move |_: &MoveDown, _, cx| {
                                step(&down, true);
                                cx.stop_propagation();
                            })
                            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                                dispatch_key(&keys, event, true, window, cx);
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(space::PX10)
                                    .px(space::PX16)
                                    .h(m::HEAD_HEIGHT)
                                    .border_b_1()
                                    .border_color(t.line)
                                    .child(
                                        Icon::new(IconName::Search)
                                            .size(m::SEARCH_ICON)
                                            .color(t.muted),
                                    )
                                    .child(
                                        div()
                                            .id("palette-query")
                                            .debug_selector(|| "palette-query".to_owned())
                                            .role(Role::ComboBox)
                                            .aria_label(query_name)
                                            .aria_expanded(true)
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                bare_input(&self.query, query_name, &t, window, cx)
                                                    .text_size(m::QUERY_FONT),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .font_family(fonts::MONO)
                                            .font_weight(font::MEDIUM)
                                            .text_size(font::CAPTION)
                                            .text_color(t.faint)
                                            .child("Esc"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("palette-list")
                                    .role(Role::ListBox)
                                    .aria_label("Results")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .p(space::PX6)
                                    .children(rows)
                                    .when(empty, |d| {
                                        d.child(
                                            static_text("palette-empty", "No matches")
                                                .debug_selector(|| "palette-empty".to_owned())
                                                .p(m::EMPTY_PADDING)
                                                .text_center()
                                                .text_size(font::BODY)
                                                .text_color(t.muted),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .gap(space::PX16)
                                    .px(space::PX16)
                                    .py(space::PX8)
                                    .border_t_1()
                                    .border_color(t.line)
                                    .font_family(fonts::MONO)
                                    .font_weight(font::MEDIUM)
                                    .text_size(font::CAPTION)
                                    .text_color(t.faint)
                                    .child("↑↓ navigate")
                                    .child("↵ run")
                                    .child("Esc close"),
                            ),
                        &self.trap,
                    )),
            ),
        )
        .with_priority(1)
        .into_any_element()
    }
}

/// One entry (`.palette-row`), with its section header.
fn palette_row(r: PaletteRow, store: &Arc<AppStore>, t: &gitaverse_ui_theme::Theme) -> AnyElement {
    let key = format!("{}-{}", r.item.section, r.item.label);
    let debug = format!("palette-row-{}", r.item.label);
    let run = Arc::clone(store);
    let hover = Arc::clone(store);
    let index = r.index;
    let item = r.item.clone();
    let header = r.header.map(|h| {
        div()
            .pt(m::SECTION_PADDING_TOP)
            .pb(space::PX4)
            .px(space::PX10)
            .text_size(font::CAPTION)
            .font_weight(font::SEMIBOLD)
            .text_color(t.faint)
            .child(h.to_uppercase())
    });
    div()
        .children(header)
        .child(
            div()
                .id(ElementId::Name(key.into()))
                .debug_selector(move || debug)
                .role(Role::ListBoxOption)
                .aria_label(r.item.label.clone())
                .aria_selected(r.active)
                .when(r.active, |d| {
                    d.aria_active_descendant()
                        .bg(t.accent_soft)
                        .border_l_2()
                        .border_color(t.accent)
                })
                .flex()
                .items_center()
                .gap(space::PX10)
                .h(row::PALETTE)
                .px(space::PX10)
                .rounded(radius::CONTROL)
                .cursor_pointer()
                .child(Icon::new(section_icon(&r.item.section)).color(t.muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(font::BODY)
                        .child(r.item.label.clone()),
                )
                .when(!r.item.keys.is_empty(), |d| {
                    d.child(kbd(r.item.keys.clone(), t))
                })
                .on_hover(move |hovered, _, _| {
                    if *hovered {
                        hover.update(|s| {
                            if s.p_idx == index {
                                return false;
                            }
                            s.p_idx = index;
                            true
                        });
                    }
                })
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    tracing::debug!(section = %item.section, "ui.palette.run");
                    run.run_palette_item(&item);
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gitaverse_ui_model::Callback;

    use super::*;

    fn item(section: &str, label: &str) -> PaletteItem {
        PaletteItem {
            section: section.to_owned(),
            label: label.to_owned(),
            keys: String::new(),
            run: Callback::new(|| {}),
        }
    }

    #[test]
    fn sections_get_a_header_above_their_first_entry() {
        let rows = palette_rows(
            vec![
                item("Commands", "Fetch"),
                item("Commands", "Pull"),
                item("Settings", "Theme: dark"),
                item("Commands", "Push"),
            ],
            1,
        );
        let headers: Vec<Option<&str>> = rows.iter().map(|r| r.header.as_deref()).collect();
        assert_eq!(
            headers,
            [Some("Commands"), None, Some("Settings"), Some("Commands")]
        );
        let active: Vec<bool> = rows.iter().map(|r| r.active).collect();
        assert_eq!(active, [false, true, false, false]);
        assert_eq!(rows[3].index, 3);
        assert_eq!(palette_rows(Vec::new(), 0), []);
    }

    #[test]
    fn sections_have_their_icons() {
        assert_eq!(section_icon("Commands"), IconName::Bolt);
        assert_eq!(section_icon("Settings"), IconName::Tune);
        assert_eq!(section_icon("Branches"), IconName::ForkRight);
        assert_eq!(section_icon("Files"), IconName::Description);
        assert_eq!(section_icon("Repositories"), IconName::FolderOpen);
        assert_eq!(section_icon("Worktrees"), IconName::AccountTree);
        assert_eq!(section_icon("Profiles"), IconName::Person);
        assert_eq!(section_icon("Scenarios"), IconName::Bolt);
        assert_eq!(section_icon("Remote branches"), IconName::Cloud);
        assert_eq!(section_icon("Tags"), IconName::Sell);
        assert_eq!(section_icon("Merged work"), IconName::CallMerge);
    }

    #[test]
    fn each_mode_names_its_query_and_dialog() {
        assert_eq!(
            palette_names(PaletteMode::Commands),
            (PALETTE_QUERY, "Command palette")
        );
        assert_eq!(
            palette_names(PaletteMode::Branches),
            (BRANCH_QUERY, "Go to branch")
        );
    }
}
