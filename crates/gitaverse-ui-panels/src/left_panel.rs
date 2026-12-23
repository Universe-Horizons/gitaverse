//! The left panel (TS `components/panels/LeftPanel.tsx`): a filter box over a tree of
//! collapsible sections (worktrees, local branches in folders, remotes, pull requests, tags,
//! stashes and, in the demo, submodules) with hide and solo per branch.
//!
//! The tree's content is [`crate::tree`]; this view lays it out as a virtual list (only the
//! visible rows are built), runs the row actions on the store and keeps the filter input in
//! step with `AppState::filter`. Keyboard: Tab reaches the filter, every section header, its
//! action and every row with its tools (folders are skipped, as in TS); Up and Down move between
//! the headers and rows and scroll the target into view; Enter and Space activate;
//! double-click checks a branch out. A worktree's row opens its tab. Branches and worktrees have
//! a menu: a right click, or Shift+F10 on the focused row; a worktree also shows a `...` button.
//! The row of a worktree that was just made is scrolled into view.

use std::sync::Arc;

use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_model::worktrees::NEW_WORKTREE_LEAD;
use gitaverse_ui_model::{AppState, AppStore, RightPanelMode, ToastOptions};
use gitaverse_ui_theme::metrics::{font, icon, radius, row, space};
use gitaverse_ui_theme::widgets::{
    FocusRing as _, IconButton, MeasuredWidth, bare_input, filter_box, hide_panel_button, labelled,
    title_label, tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, Theme, css_color, fonts, theme};
use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, FocusHandle, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListOffset, MouseButton,
    ParentElement as _, Pixels, Point, Render, Rgba, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Window, div, list,
    point, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, InputState};

use crate::elements::{VirtualRows, arrow, focusable_item};
use crate::folder_repos::more_name;
use crate::sizes;
use crate::tree::{
    INDENT, Row, RowAction, RowMenu, TreeItem, WorktreeMarks, tree_items, worktree_key,
};

/// The filter's placeholder.
pub const FILTER_PLACEHOLDER: &str = "Filter  (Ctrl+Alt+F)";
/// The placeholder where the panel is too narrow for the keys.
const FILTER_PLACEHOLDER_SHORT: &str = "Filter";
/// The filter's accessible name.
pub const FILTER_LABEL: &str = "Filter branches, tags, stashes and worktrees";

/// Runs a row action on the store.
pub fn run_row_action(store: &AppStore, action: &RowAction) {
    match action {
        RowAction::Select(id) => store.select(id),
        RowAction::Checkout(li) => store.checkout(*li),
        RowAction::CheckoutBranch(name) => {
            store.checkout_branch(name, gitaverse_ui_model::CheckoutPolicy::Refuse);
        }
        RowAction::OpenPullRequest => {
            store.update(|s| {
                s.rp = RightPanelMode::PullRequest;
                s.right_open = true;
                true
            });
        }
        RowAction::Toast { msg, icon } => store.toast(
            msg.clone(),
            ToastOptions {
                icon: icon.clone(),
                ..ToastOptions::default()
            },
        ),
        RowAction::ToggleHidden(li) => store.toggle_hidden(*li),
        RowAction::ToggleSolo(li) => store.toggle_solo(*li),
        RowAction::Pop(i) => store.pop(*i),
        RowAction::DropStash(i) => store.drop_stash(*i),
        RowAction::NewBranchHere => store.new_branch_here(),
        RowAction::Fetch => store.fetch(),
        RowAction::Stash => store.stash(),
        RowAction::OpenWorktree(path) => store.open_worktree(path),
        RowAction::NewWorktree => store.open_new_worktree(),
    }
}

/// The left panel view (TS `LeftPanel`).
pub struct LeftPanel {
    store: Entity<StoreHandle>,
    filter: Entity<InputState>,
    rows: VirtualRows<TreeItem>,
    width: MeasuredWidth,
    /// Whether the panel was last drawn too narrow for its details.
    compact: bool,
    /// The key of the row under the pointer, whose buttons a compact panel shows.
    pointed: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl LeftPanel {
    /// The panel over the store; it re-renders on every store change.
    pub fn new(
        store: Entity<StoreHandle>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let initial = store.read(cx).state().filter.clone();
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(title_label(FILTER_PLACEHOLDER))
                .default_value(initial)
        });
        let typed = cx.subscribe_in(&filter, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                this.store.read(cx).store().update(|s| {
                    if s.filter == value {
                        return false;
                    }
                    s.filter = value;
                    true
                });
            }
        });
        let synced = cx.observe_in(&store, window, |this, store, window, cx| {
            let wanted = store.read(cx).state().filter.clone();
            if this.filter.read(cx).value() != wanted.as_str() {
                this.filter
                    .update(cx, |input, cx| input.set_value(wanted, window, cx));
            }
            cx.notify();
        });
        Self {
            store,
            filter,
            rows: VirtualRows::new(),
            width: MeasuredWidth::default(),
            compact: false,
            pointed: None,
            _subscriptions: vec![typed, synced],
        }
    }

    /// Moves keyboard focus to the filter (TS Ctrl+Alt+F).
    pub fn focus_filter(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.filter.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Scrolls to the row of the worktree that was just made, once the tab in front lists it.
    fn reveal_worktree(
        &self,
        s: &AppState,
        items: &[TreeItem],
        store: &Arc<AppStore>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(path) = s.worktree_to_reveal() else {
            return;
        };
        let key = worktree_key(path);
        let at = items
            .iter()
            .position(|i| matches!(i, TreeItem::Row(r) if r.key == key));
        if let Some(ix) = at {
            // The rows of a list that just changed have no height yet, so a row can only be put at
            // a place, not moved into view: the top of the list shows it when there is room,
            // else it stands a few lines from the top.
            let above = f32::from(u16::try_from(ix).unwrap_or(u16::MAX)) + 2.0;
            let fits = row::TREE * above <= self.rows.state().viewport_bounds().size.height;
            self.rows.state().scroll_to(ListOffset {
                item_ix: if fits { 0 } else { ix.saturating_sub(3) },
                offset_in_item: px(0.0),
            });
            let store = Arc::clone(store);
            cx.defer(move |_| {
                store.update(|s| s.reveal_worktree.take().is_some());
            });
        }
    }

    /// The pointer came to the row `key`, or left it.
    fn point(&mut self, key: &str, hovered: bool, cx: &mut Context<'_, Self>) {
        if hovered {
            self.pointed = Some(key.to_owned());
        } else if self.pointed.as_deref() == Some(key) {
            self.pointed = None;
        }
        // A wide panel shows every row's buttons anyway.
        if self.compact {
            cx.notify();
        }
    }

    /// The filter input.
    pub fn filter_input(&self) -> &Entity<InputState> {
        &self.filter
    }
}

/// The element id of a tree row.
pub fn tree_row_id(key: &str) -> String {
    format!("tree-row-{key}")
}

fn section_head(
    item: &TreeItem,
    focus: Option<&FocusHandle>,
    t: &Theme,
    store: &Arc<AppStore>,
) -> AnyElement {
    let TreeItem::Head {
        title,
        key,
        count,
        open,
        action,
        action_title,
        on_action,
        ..
    } = item
    else {
        return div().into_any_element();
    };
    let (title, key, open) = (*title, *key, *open);
    let toggle = Arc::clone(store);
    let act = Arc::clone(store);
    let on_action = on_action.clone();
    div()
        .w_full()
        .pt(space::PX6)
        .child(
            div()
                .id(SharedString::from(format!("sec-{title}")))
                .debug_selector(move || format!("sec-{title}"))
                .role(Role::Button)
                .aria_label(title)
                .aria_expanded(open)
                .flex()
                .items_center()
                .gap(space::PX6)
                .h(row::SECTION_HEAD)
                .px(space::PX6)
                .rounded(radius::ROW)
                .text_color(t.muted)
                .hover(|s| s.text_color(t.text))
                .cursor_pointer()
                .map(|d| focusable_item(d, focus))
                .focus_ring(t)
                .child(
                    Icon::new(if open {
                        IconName::ExpandMore
                    } else {
                        IconName::ChevronRight
                    })
                    .color(t.muted),
                )
                .child(
                    div()
                        .flex_initial()
                        .min_w_0()
                        .truncate()
                        .text_size(font::LABEL)
                        .font_weight(font::SEMIBOLD)
                        .child(title.to_uppercase()),
                )
                .child(
                    div()
                        .font_family(fonts::MONO)
                        .text_size(font::LABEL)
                        .text_color(t.faint)
                        .child(count.to_string()),
                )
                .child(div().flex_1())
                .child(
                    IconButton::new(
                        SharedString::from(format!("sec-action-{title}")),
                        *action,
                        *action_title,
                    )
                    .title(*action_title)
                    .size(icon::DEFAULT)
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        run_row_action(&act, &on_action);
                    }),
                )
                .on_click(move |_, _, _| {
                    toggle.update(|s| {
                        s.collapsed.insert(key.to_owned(), open);
                        true
                    });
                }),
        )
        .into_any_element()
}

/// How much of a row there is room for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Room {
    /// All of it.
    Whole,
    /// A compact panel, so that the name can be read: a row with tools leaves out how the
    /// branch stands to its remote, which the graph shows too, and the tools that are not on.
    Name,
    /// The row of a compact panel that is pointed at or has the focus: the name and the tools.
    Tools,
}

/// The quiet line of a section without rows.
fn section_note(text: &'static str, t: &Theme) -> AnyElement {
    labelled("left-note", text)
        .debug_selector(|| "left-note".to_owned())
        .w_full()
        .py(space::PX4)
        .pl(px(f32::from(INDENT)))
        .pr(space::PX6)
        .text_size(font::SMALL)
        .text_color(t.muted)
        .whitespace_normal()
        .child(text)
        .into_any_element()
}

/// A line that does what its text says: the visible way into an empty section.
fn section_link(
    text: &'static str,
    action: &RowAction,
    focus: Option<&FocusHandle>,
    t: &Theme,
    store: &Arc<AppStore>,
) -> AnyElement {
    let (store, action) = (Arc::clone(store), action.clone());
    div()
        .id("left-link")
        .debug_selector(|| "left-link".to_owned())
        .role(Role::Button)
        .aria_label(text)
        .w_full()
        .flex()
        .items_center()
        .gap(space::PX7)
        .h(row::TREE)
        .pl(px(f32::from(INDENT)))
        .pr(space::PX6)
        .rounded(radius::ROW)
        .text_size(font::UI)
        .text_color(t.accent)
        .cursor_pointer()
        .hover(|s| s.bg(t.surface))
        .map(|d| focusable_item(d, focus))
        .focus_ring(t)
        .tooltip(tooltip(NEW_WORKTREE_LEAD))
        .on_click(move |_, _, _| run_row_action(&store, &action))
        .child(
            Icon::new(IconName::Add)
                .size(sizes::TREE_ICON)
                .color(t.accent),
        )
        .child(div().min_w_0().truncate().child(text))
        .into_any_element()
}

/// Cuts a name that is too long: at the end, or at the start when that says the least.
fn cut_name(name: Div, at_start: bool) -> Div {
    if at_start {
        name.overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis_start()
    } else {
        name.truncate()
    }
}

/// The name of a row. What a worktree's name has in common with the main folder's is quiet.
fn row_name(r: &Row, t: &Theme) -> StyledText {
    let quiet = HighlightStyle {
        color: Some(t.muted.into()),
        ..HighlightStyle::default()
    };
    let shared = (r.shared_start > 0).then_some((0..r.shared_start, quiet));
    StyledText::new(r.label.clone()).with_highlights(shared)
}

/// The branch of a worktree, at the right in the room that the folder's name leaves: the name is
/// what tells the rows apart. Branches of one kind start alike, so a long one loses its start;
/// a short one is whole or not shown at all, since its last letters alone say nothing. The tooltip has it whole.
fn worktree_branch(id: &str, branch: &str, color: Rgba) -> Div {
    let selector = format!("{id}-branch");
    let letters = branch.chars().count().min(sizes::WORKTREE_BRANCH_LETTERS);
    let letters = f32::from(u8::try_from(letters).unwrap_or(0));
    let least = (font::CAPTION * sizes::MONO_ADVANCE * letters).ceil();
    let line = font::CAPTION * 1.6;
    // Too narrow for `least`, the text goes to a second line, which is outside the box.
    div()
        .flex_1()
        .min_w_0()
        .h(line)
        .overflow_hidden()
        .flex()
        .flex_wrap()
        .child(div().flex_none().w(px(0.0)).h(line))
        .child(
            div()
                .debug_selector(move || selector)
                .flex_1()
                .min_w(least)
                .h(line)
                .line_height(line)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_start()
                .text_right()
                .font_family(fonts::MONO)
                .font_weight(font::MEDIUM)
                .text_size(font::CAPTION)
                .text_color(color)
                .child(branch.to_owned()),
        )
}

/// The marks of a worktree after its name; the row's tooltip says them in words.
fn worktree_marks(id: &str, m: &WorktreeMarks, t: &Theme) -> Div {
    let mark = |name: &str, icon: IconName, color: Rgba| {
        let selector = format!("{id}-mark-{name}");
        div()
            .debug_selector(move || selector)
            .flex_none()
            .child(Icon::new(icon).size(icon::SMALL).color(color))
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::PX4)
        .when(m.shown, |d| {
            d.child(mark("shown", IconName::CheckCircle, t.accent))
        })
        .when(m.changes > 0, |d| {
            let selector = format!("{id}-mark-changes");
            d.child(
                div()
                    .debug_selector(move || selector)
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::PX3)
                    .font_family(fonts::MONO)
                    .font_weight(font::MEDIUM)
                    .text_size(font::CAPTION)
                    .text_color(t.warn)
                    .child(
                        div()
                            .flex_none()
                            .size(sizes::CHANGES_DOT)
                            .rounded_full()
                            .bg(t.warn),
                    )
                    .child(m.changes.to_string()),
            )
        })
        .when(m.locked, |d| {
            d.child(mark("locked", IconName::Lock, t.muted))
        })
        .when(m.missing, |d| {
            d.child(mark("missing", IconName::Warning, t.warn))
        })
}

/// Opens the menu of a row at `at`.
fn open_row_menu(store: &AppStore, menu: &RowMenu, at: Point<Pixels>) {
    let (x, y) = (f64::from(f32::from(at.x)), f64::from(f32::from(at.y)));
    match menu {
        RowMenu::Worktree(path) => store.open_worktree_menu(path, x, y),
        RowMenu::Branch { name, remote } => store.open_branch_menu(name, remote.as_deref(), x, y),
        RowMenu::Lane(li) => store.open_lane_menu(*li, x, y),
    }
}

/// The right click and Shift+F10 of a row with a menu, and the `...` button of a worktree's where
/// there is `room` for tools; `below` is where the menu goes when no pointer says so.
fn with_row_menu(
    row: Stateful<Div>,
    r: &Row,
    room: Room,
    below: impl Fn() -> Option<Point<Pixels>> + 'static,
    t: &Theme,
    store: &Arc<AppStore>,
) -> Stateful<Div> {
    let Some(menu) = &r.menu else { return row };
    let (by_click, by_key, by_button) = (Arc::clone(store), Arc::clone(store), Arc::clone(store));
    let (click_menu, key_menu, menu) = (menu.clone(), menu.clone(), menu.clone());
    let row = row
        .on_mouse_down(MouseButton::Right, move |event, _, cx| {
            cx.stop_propagation();
            open_row_menu(&by_click, &click_menu, event.position);
        })
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            let key = &event.keystroke;
            if key.key == "f10" && key.modifiers.shift {
                cx.stop_propagation();
                open_row_menu(&by_key, &key_menu, below().unwrap_or_default());
            }
        });
    if r.worktree.is_none() || room == Room::Name {
        return row;
    }
    row.child(
        IconButton::new(
            SharedString::from(format!("{}-menu", tree_row_id(&r.key))),
            IconName::MoreHoriz,
            more_name(&r.label),
        )
        .title("More actions")
        .color(t.muted)
        .on_click(move |event, _, cx| {
            cx.stop_propagation();
            open_row_menu(&by_button, &menu, event.position());
        }),
    )
}

/// A row, with what there is `room` for beside its name.
fn tree_row(
    r: &Row,
    focus: Option<&FocusHandle>,
    room: Room,
    below: impl Fn() -> Option<Point<Pixels>> + 'static,
    t: &Theme,
    store: &Arc<AppStore>,
) -> AnyElement {
    let id = tree_row_id(&r.key);
    let debug = id.clone();
    let icon_color = css_color(&r.icon_color, t).unwrap_or(t.muted);
    let meta_color = css_color(&r.meta_color, t).unwrap_or(t.muted);
    let click = r.on_click.clone();
    let double = r.on_double.clone();
    let on_store = Arc::clone(store);
    // One click opens a worktree; the second one of a double click has nothing left to do.
    let once = r.worktree.is_some();
    let marks = r.worktree.as_ref().map(|m| worktree_marks(&id, m, t));
    let branch = worktree_branch(&id, &r.meta, meta_color);
    let elsewhere = format!("{id}-elsewhere");
    let name = format!("{id}-name");
    // A compact panel leaves out how a branch stands to its remote.
    let all = room == Room::Whole || r.tools.is_empty();
    let faded = r.dim || r.worktree.as_ref().is_some_and(|m| m.missing);
    let tools: Vec<_> = r
        .tools
        .iter()
        .filter(|tool| tool.on || room != Room::Name)
        .map(|tool| {
            let tool_store = Arc::clone(store);
            let action = tool.action.clone();
            IconButton::new(
                SharedString::from(format!("{id}-{}", tool.icon.as_str())),
                tool.icon,
                r.tool_label(tool),
            )
            .title(tool.title.clone())
            .color(css_color(&tool.color, t).unwrap_or(t.faint))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                run_row_action(&tool_store, &action);
            })
        })
        .collect();
    let row = div()
        .id(SharedString::from(id))
        .debug_selector(move || debug)
        .role(Role::TreeItem)
        .aria_label(r.label.clone())
        .w_full()
        .when(r.title.is_some(), |d| {
            d.aria_description(r.tooltip().to_owned())
        })
        .flex()
        .items_center()
        .gap(space::PX7)
        .h(row::TREE)
        .pl(px(f32::from(r.indent)))
        .pr(space::PX6)
        .rounded(radius::ROW)
        .cursor_pointer()
        .hover(|s| s.bg(t.surface))
        .when(r.dim, |d| d.opacity(sizes::DIM_OPACITY))
        .when(!r.folder, |d| focusable_item(d, focus).focus_ring(t))
        .tooltip(tooltip(r.tooltip().to_owned()))
        .when_some(r.hover_lane, |d, li| {
            let hover = Arc::clone(store);
            d.on_hover(move |hovered, _, _| {
                let lane = hovered.then_some(li);
                hover.update(|s| {
                    if s.hover_lane == lane {
                        return false;
                    }
                    s.hover_lane = lane;
                    true
                });
            })
        })
        .on_click(move |event, _, _| {
            if let Some(action) = &click
                && !(once && event.click_count() > 1)
            {
                run_row_action(&on_store, action);
            }
            if event.click_count() == 2
                && let Some(action) = &double
            {
                run_row_action(&on_store, action);
            }
        })
        .child(
            Icon::new(r.icon)
                .size(sizes::TREE_ICON)
                .color(icon_color)
                .fill(r.fill),
        )
        .child(
            div()
                .min_w_0()
                // A worktree's marks follow its name, so the name takes only its own width.
                .when(!once, gpui::Styled::flex_1)
                .map(|d| cut_name(d, r.shared_start > 0))
                .text_size(font::UI)
                .font_weight(if r.bold {
                    font::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .when(faded, |d| d.text_color(t.muted))
                .debug_selector(move || name)
                .child(row_name(r, t)),
        )
        .children(marks)
        .when(r.elsewhere, |d| {
            d.child(
                div().debug_selector(move || elsewhere).flex_none().child(
                    Icon::new(IconName::Worktree)
                        .size(icon::SMALL)
                        .color(t.muted),
                ),
            )
        })
        .when(once, |d| d.child(branch))
        .when(!once && !r.meta.is_empty() && all, |d| {
            d.child(
                div()
                    .flex_none()
                    .font_family(fonts::MONO)
                    .font_weight(font::MEDIUM)
                    .text_size(font::CAPTION)
                    .text_color(meta_color)
                    .whitespace_nowrap()
                    .child(r.meta.clone()),
            )
        })
        .children(tools);
    with_row_menu(row, r, room, below, t, store).into_any_element()
}

/// The focus key of a tree item: section headers and rows are focusable, folders are not.
fn focus_key(item: &TreeItem) -> Option<String> {
    match item {
        TreeItem::Head { title, .. } => Some(format!("head:{title}")),
        TreeItem::Row(r) => (!r.folder).then(|| format!("row:{}", r.key)),
        TreeItem::Link(text, _) => Some(format!("link:{text}")),
        TreeItem::Note(_) => None,
    }
}

impl Render for LeftPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let handle = self.store.read(cx);
        let s = handle.state();
        let store = handle.store().clone();
        let t = *theme(cx);
        let compact = self.width.get() < sizes::TREE_DETAILS_FROM;
        if self.compact != compact {
            self.compact = compact;
            let hint = if compact {
                FILTER_PLACEHOLDER_SHORT.into()
            } else {
                SharedString::from(title_label(FILTER_PLACEHOLDER))
            };
            self.filter
                .update(cx, |input, cx| input.set_placeholder(hint, window, cx));
        }
        self.rows.set(tree_items(&s), focus_key, cx);
        let items = self.rows.items();
        self.reveal_worktree(&s, &items, &store, cx);
        let focus = self.rows.focus_handles();
        let state = self.rows.state();
        let hide = hide_panel_button(&store, Panel::Left, &t);
        let pointed = self.pointed.clone();
        let view = cx.weak_entity();
        let tree = list(self.rows.state(), move |ix, window, cx| {
            let t = *theme(cx);
            let handle = focus.get(ix).and_then(Option::as_ref);
            let item = match items.get(ix) {
                Some(item @ TreeItem::Head { .. }) => section_head(item, handle, &t, &store),
                Some(TreeItem::Row(r)) => {
                    let used = pointed.as_ref() == Some(&r.key)
                        || handle.is_some_and(|h| h.contains_focused(window, cx));
                    let room = match (compact, used) {
                        (false, _) => Room::Whole,
                        (true, false) => Room::Name,
                        (true, true) => Room::Tools,
                    };
                    let state = state.clone();
                    let below = move || {
                        let bounds = state.bounds_for_item(ix)?;
                        Some(bounds.origin + point(space::PX24, row::TREE))
                    };
                    let (view, key) = (view.clone(), r.key.clone());
                    div()
                        .id(SharedString::from(format!("point-{key}")))
                        .on_hover(move |hovered, _, cx| {
                            let _ = view.update(cx, |this, cx| this.point(&key, *hovered, cx));
                        })
                        .child(tree_row(r, handle, room, below, &t, &store))
                        .into_any_element()
                }
                Some(TreeItem::Note(text)) => section_note(text, &t),
                Some(TreeItem::Link(text, action)) => {
                    section_link(text, action, handle, &t, &store)
                }
                None => div().into_any_element(),
            };
            // TS `padding: 0 6px 12px` on the scrolling tree: the bottom padding follows the
            // last row inside the scroll, it does not shorten the visible list.
            if ix + 1 == items.len() {
                div().pb(space::PX12).child(item).into_any_element()
            } else {
                item
            }
        })
        .size_full();
        div()
            .id("left-panel")
            .relative()
            .role(Role::Complementary)
            .aria_label("Branches and references")
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .text_color(t.text)
            .font_family(fonts::SANS)
            .child(self.width.probe(cx))
            .child(
                div()
                    .pt(space::PX10)
                    .pl(space::PX10)
                    .pr(sizes::HIDE_BUTTON_ROOM)
                    .pb(space::PX6)
                    .child(
                        filter_box(IconName::FilterList, &t)
                            .debug_selector(|| "left-filter".to_owned())
                            .child(bare_input(&self.filter, FILTER_LABEL, &t, window, cx)),
                    ),
            )
            .child(
                div()
                    .id("left-tree")
                    .debug_selector(|| "left-tree".to_owned())
                    .role(Role::Tree)
                    .aria_label("References")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px(space::PX6)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if let Some(down) = arrow(event)
                            && this.rows.move_focus(down, window, cx)
                        {
                            cx.stop_propagation();
                        }
                    }))
                    .child(tree),
            )
            // Beside the filter, but after the tree for Tab, which goes from the filter
            // straight into the tree.
            .child(
                div()
                    .absolute()
                    .top(sizes::HIDE_BUTTON_TOP)
                    .right(sizes::HIDE_BUTTON_RIGHT)
                    .child(hide),
            )
    }
}
