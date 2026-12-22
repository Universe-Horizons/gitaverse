//! The left panel (TS `components/panels/LeftPanel.tsx`): a filter box over a tree of
//! collapsible sections (local branches in folders, remotes, pull requests, tags, stashes and,
//! in the demo, worktrees and submodules) with hide and solo per branch.
//!
//! The tree's content is [`crate::tree`]; this view lays it out as a virtual list (only the
//! visible rows are built), runs the row actions on the store and keeps the filter input in
//! step with `AppState::filter`. Keyboard: Tab reaches the filter, every section header, its
//! action and every row with its tools (folders are skipped, as in TS); Up and Down move between
//! the headers and rows and scroll the target into view; Enter and Space activate;
//! double-click checks a branch out.

use std::sync::Arc;

use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_model::{AppStore, RightPanelMode, ToastOptions};
use gitaverse_ui_theme::metrics::{font, radius, row, space};
use gitaverse_ui_theme::widgets::{
    FocusRing as _, IconButton, MeasuredWidth, bare_input, filter_box, hide_panel_button,
    title_label, tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, Theme, css_color, fonts, theme};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, list,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, InputState};

use crate::elements::{VirtualRows, arrow, focusable_item};
use crate::sizes;
use crate::tree::{Row, RowAction, TreeItem, tree_items};

/// The filter's placeholder.
pub const FILTER_PLACEHOLDER: &str = "Filter  (Ctrl+Alt+F)";
/// The placeholder where the panel is too narrow for the keys.
const FILTER_PLACEHOLDER_SHORT: &str = "Filter";
/// The filter's accessible name.
pub const FILTER_LABEL: &str = "Filter branches, tags and stashes";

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
    let (title, open) = (*title, *open);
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
                    .size(gitaverse_ui_theme::metrics::icon::DEFAULT)
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        run_row_action(&act, &on_action);
                    }),
                )
                .on_click(move |_, _, _| {
                    toggle.update(|s| {
                        s.collapsed.insert(title.to_owned(), open);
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

/// A row, with what there is `room` for beside its name.
fn tree_row(
    r: &Row,
    focus: Option<&FocusHandle>,
    room: Room,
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
    div()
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
            if let Some(action) = &click {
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
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(font::UI)
                .font_weight(if r.bold {
                    font::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .child(r.label.clone()),
        )
        .when(room == Room::Whole || r.tools.is_empty(), |d| {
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
        .children(tools)
        .into_any_element()
}

/// The focus key of a tree item: section headers and rows are focusable, folders are not.
fn focus_key(item: &TreeItem) -> Option<String> {
    match item {
        TreeItem::Head { title, .. } => Some(format!("head:{title}")),
        TreeItem::Row(r) => (!r.folder).then(|| format!("row:{}", r.key)),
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
        let focus = self.rows.focus_handles();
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
                    let (view, key) = (view.clone(), r.key.clone());
                    div()
                        .id(SharedString::from(format!("point-{key}")))
                        .on_hover(move |hovered, _, cx| {
                            let _ = view.update(cx, |this, cx| this.point(&key, *hovered, cx));
                        })
                        .child(tree_row(r, handle, room, &t, &store))
                        .into_any_element()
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
