//! The toolbar (TS `components/Toolbar.tsx`): Undo and Redo, Fetch, Pull with its mode menu,
//! Push, Branch, Stash, Pop, Terminal, Imagination and Architecture (Rust additions) and the
//! command-palette trigger. A folder tab (a folder without git, Rust addition) has no
//! repository to act on: its toolbar holds "Initialize git", Imagination, Architecture,
//! Terminal and the palette trigger only.
//!
//! Architecture (F-197) is a toggle button: selected while the tab shows its Architecture
//! instead of its usual content, with the tooltip that says where it goes
//! (`gitaverse_ui_model::architecture::toolbar_tooltip`). It is not drawn on a tab that has no
//! architecture (the start and loading tabs).
//!
//! The buttons at the two ends of the bar hide and show the panels around the graph (Rust
//! addition), or Architecture's outline and details in their places. A tab without the panels
//! has no such buttons.

use std::sync::Arc;

use gitaverse_ui_model::architecture::toolbar_tooltip;
use gitaverse_ui_model::keyboard::imagination;
use gitaverse_ui_model::panels::{NO_BOTTOM_PANE, Panel};
use gitaverse_ui_model::{AppState, PullMode, TabKind};
use gitaverse_ui_theme::metrics::{self, control, font, frame, radius, space};
use gitaverse_ui_theme::widgets::{
    FocusRing as _, kbd, menu, panel_icon, separator_vertical, tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, Theme, fonts, theme};
use gpui::{
    AnyElement, Context, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Toggled, Window, anchored, deferred, div, prelude::FluentBuilder as _,
};

use crate::chrome::{
    IMAGINATION_TITLE, PALETTE_TRIGGER_TEXT, PULL_MODES, pull_count, pull_title, push_count,
    redo_title, undo_title,
};
use crate::elements::ToolButton;
use crate::sizes;

/// The toolbar view (TS `Toolbar`).
pub struct Toolbar {
    store: Entity<StoreHandle>,
}

impl Toolbar {
    /// The toolbar over the store; it re-renders on every store change.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }
}

/// The id of a pull mode's menu entry.
pub fn pull_mode_id(mode: PullMode) -> &'static str {
    match mode {
        PullMode::Ff => "pull-mode-ff",
        PullMode::FfOnly => "pull-mode-ffonly",
        PullMode::Rebase => "pull-mode-rebase",
    }
}

/// A pull mode entry (`.menu-rich` with a check mark, `role="menuitemradio"`).
fn pull_mode_item(
    mode: PullMode,
    label: &'static str,
    sub: &'static str,
    checked: bool,
    t: &Theme,
    on_click: impl Fn(&mut gpui::App) + 'static,
) -> AnyElement {
    let id = pull_mode_id(mode);
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::MenuItemRadio)
        .aria_label(label)
        .aria_description(sub)
        .aria_toggled(if checked {
            Toggled::True
        } else {
            Toggled::False
        })
        .flex()
        .items_start()
        .gap(space::PX10)
        .w_full()
        .px(space::PX10)
        .py(space::PX8)
        .rounded(radius::CONTROL)
        .text_color(t.text)
        .cursor_pointer()
        .hover(|s| s.bg(t.surface))
        .tab_index(0)
        .focus_ring(t)
        .child(
            div()
                .flex_none()
                .w(metrics::icon::DEFAULT)
                .when(checked, |d| {
                    d.child(Icon::new(IconName::Check).color(t.accent))
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(space::PX2)
                .min_w_0()
                .child(div().text_size(font::UI).child(label))
                .child(
                    div()
                        .text_size(font::SMALL)
                        .text_color(t.muted)
                        .whitespace_normal()
                        .child(sub),
                ),
        )
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            on_click(cx);
        })
        .into_any_element()
}

/// The accessible shortcut of the Architecture button (ui-spec.md section 2).
pub const ARCHITECTURE_KEYS: &str = "Control+Shift+A";

/// The Architecture button (F-197): it shows the tab's Architecture and goes back, selected
/// while Architecture is shown; `None` on a tab without one.
fn architecture_button(
    s: &AppState,
    folder: bool,
    store: &Arc<gitaverse_ui_model::AppStore>,
) -> Option<ToolButton> {
    s.architecture_key()?;
    let shown = s.architecture_shown();
    let store = Arc::clone(store);
    Some(
        ToolButton::new(
            "architecture",
            IconName::AccountTree,
            "Architecture",
            toolbar_tooltip(shown, folder),
        )
        .on(shown)
        .shortcut(ARCHITECTURE_KEYS)
        .on_click(move |_, _, _| store.toggle_architecture()),
    )
}

/// The button that hides and shows `panel` (Rust addition). Architecture has no bottom pane:
/// its button is disabled there and says so. `None` on a tab without the panels.
fn panel_button(
    s: &AppState,
    panel: Panel,
    store: &Arc<gitaverse_ui_model::AppStore>,
) -> Option<ToolButton> {
    let id = match panel {
        Panel::Left => "left-panel",
        Panel::Bottom => "bottom-pane",
        Panel::Right => "right-panel",
    };
    let button = |open: bool, title: String| {
        ToolButton::new(id, panel_icon(panel), panel.toggle_name(open), title).panel(open)
    };
    match s.panel_open(panel) {
        Some(open) => {
            let store = Arc::clone(store);
            Some(
                button(open, panel.toggle_title(open))
                    .shortcut(panel.aria_keys())
                    .on_click(move |_, _, _| {
                        store.toggle_panel(panel);
                    }),
            )
        }
        None => s
            .architecture_shown()
            .then(|| button(false, NO_BOTTOM_PANE.to_owned()).disabled()),
    }
}

/// The toolbar's bar, named `label`.
fn toolbar_frame(label: &'static str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id("toolbar")
        .debug_selector(|| "tool-bar".to_owned())
        .role(Role::Toolbar)
        .aria_label(label)
        .flex()
        .flex_none()
        .items_center()
        .gap(space::PX4)
        .h(frame::TOOLBAR)
        .px(space::PX12)
        .bg(t.panel)
        .border_b_1()
        .border_color(t.line)
        .text_color(t.text)
        .font_family(fonts::SANS)
        .whitespace_nowrap()
        .overflow_hidden()
        .min_w_0()
}

impl Render for Toolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let handle = self.store.read(cx);
        let s = handle.state();
        let store = handle.store().clone();
        let t = *theme(cx);
        let narrow = window.viewport_size().width <= metrics::layout::NARROW_WINDOW;
        let (undo_tip, undo_off) = undo_title(&s);
        let (redo_tip, redo_off) = redo_title(&s);
        let menu_open = s.pull_menu;

        let action = |f: fn(&gitaverse_ui_model::AppStore)| {
            let store = store.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, _: &mut gpui::App| f(&store)
        };

        let caret_store = store.clone();
        let caret = div()
            .id("pull-options")
            .debug_selector(|| "pull-options".to_owned())
            .role(Role::Button)
            .aria_label("Pull options")
            .aria_expanded(menu_open)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(control::TOOLBAR_BUTTON_HEIGHT)
            .w(control::SPLIT_CARET_WIDTH)
            .rounded_r(radius::CONTROL)
            .cursor_pointer()
            .hover(|st| st.bg(t.surface))
            .tab_index(0)
            .focus_ring(&t)
            .child(Icon::new(IconName::ExpandMore).color(t.muted))
            .tooltip(tooltip("Pull options"))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                caret_store.update(|s| {
                    s.pull_menu = !s.pull_menu;
                    true
                });
            });

        let pull_menu = menu_open.then(|| {
            let items = PULL_MODES.iter().map(|&(mode, label, sub)| {
                let store = store.clone();
                pull_mode_item(mode, label, sub, s.pull_mode == mode, &t, move |_| {
                    store.set_pull_mode(mode, label);
                })
            });
            div().absolute().top(sizes::PULL_MENU_TOP).left_0().child(
                deferred(
                    anchored().child(
                        menu("pull-menu", "Pull options", &t)
                            .debug_selector(|| "pull-menu".to_owned())
                            .w(sizes::PULL_MENU_WIDTH)
                            .children(items)
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            }),
                    ),
                )
                .with_priority(1),
            )
        });

        let palette_store = store.clone();
        let palette = div()
            .id(ElementId::Name(SharedString::new_static("palette-trigger")))
            .debug_selector(|| "palette-trigger".to_owned())
            .role(Role::Button)
            .aria_label(PALETTE_TRIGGER_TEXT)
            .aria_keyshortcuts("Control+P")
            .flex()
            .items_center()
            .gap(space::PX10)
            .h(control::FILTER_HEIGHT)
            .flex_basis(sizes::PALETTE_TRIGGER_BASIS)
            .flex_shrink(1.0)
            .min_w(sizes::PALETTE_TRIGGER_MIN)
            .pl(space::PX10)
            .pr(space::PX6)
            .rounded(radius::FIELD)
            .border_1()
            .border_color(t.line)
            .bg(t.surface)
            .text_color(t.muted)
            .text_size(font::UI)
            .cursor_pointer()
            .hover(|st| st.border_color(t.line2))
            .tab_index(0)
            .focus_ring(&t)
            .child(
                Icon::new(IconName::Search)
                    .size(sizes::PALETTE_ICON)
                    .color(t.muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(!narrow, |d| d.child(PALETTE_TRIGGER_TEXT)),
            )
            .child(kbd("Ctrl P", &t).bg(t.raised).border_color(t.line))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                palette_store.open_palette();
            });
        // The panels' buttons lie at the ends of the bar, each at its panel's side.
        let left_button = panel_button(&s, Panel::Left, &store);
        let end_buttons =
            [Panel::Bottom, Panel::Right].map(|panel| panel_button(&s, panel, &store));
        let end_buttons = end_buttons.into_iter().flatten().collect::<Vec<_>>();
        let folder = s
            .active_tab()
            .is_some_and(|tab| tab.kind == TabKind::Folder);
        if folder {
            return toolbar_frame("Folder actions", &t)
                .children(left_button)
                .child(
                    ToolButton::new(
                        "init",
                        IconName::AddBox,
                        "Initialize git",
                        "Make this folder a git repository",
                    )
                    .warn()
                    .on_click(action(gitaverse_ui_model::AppStore::init_active)),
                )
                .child(
                    ToolButton::new(
                        "imagination",
                        IconName::Edit,
                        "Imagination",
                        IMAGINATION_TITLE,
                    )
                    .shortcut(imagination::OPEN_ARIA_KEYS)
                    .on_click(action(gitaverse_ui_model::AppStore::open_imagination)),
                )
                .children(architecture_button(&s, true, &store))
                .child(separator_vertical(&t))
                .child(
                    ToolButton::new(
                        "terminal",
                        IconName::Terminal,
                        "Terminal",
                        "Open in terminal (Ctrl+`)",
                    )
                    .shortcut("Control+`")
                    .on_click(action(gitaverse_ui_model::AppStore::open_terminal)),
                )
                .child(div().flex_1())
                .child(palette)
                .children(end_buttons)
                .into_any_element();
        }
        toolbar_frame("Repository actions", &t)
            .children(left_button)
            .child(
                ToolButton::new("undo", IconName::Undo, "Undo", undo_tip)
                    .off(undo_off)
                    .words_from(metrics::layout::ALL_WORDS_FROM)
                    .shortcut("Control+Z")
                    .on_click(action(gitaverse_ui_model::AppStore::undo)),
            )
            .child(
                ToolButton::new("redo", IconName::Redo, "Redo", redo_tip)
                    .off(redo_off)
                    .words_from(metrics::layout::ALL_WORDS_FROM)
                    .shortcut("Control+Shift+Z")
                    .on_click(action(gitaverse_ui_model::AppStore::redo)),
            )
            .child(separator_vertical(&t))
            .child(
                ToolButton::new(
                    "fetch",
                    IconName::Sync,
                    "Fetch",
                    "Fetch all remotes (Ctrl+Shift+F)",
                )
                .shortcut("Control+Shift+F")
                .on_click(action(gitaverse_ui_model::AppStore::fetch)),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_none()
                    .child(
                        ToolButton::new("pull", IconName::South, "Pull", pull_title(s.pull_mode))
                            .count(pull_count(&s))
                            .split()
                            .on_click(action(gitaverse_ui_model::AppStore::pull)),
                    )
                    .child(caret)
                    .children(pull_menu),
            )
            .child(
                ToolButton::new("push", IconName::North, "Push", "Push (Ctrl+Shift+P)")
                    .count(push_count(&s))
                    .shortcut("Control+Shift+P")
                    .on_click(action(gitaverse_ui_model::AppStore::push)),
            )
            .child(separator_vertical(&t))
            .child(
                ToolButton::new(
                    "branch",
                    IconName::ForkRight,
                    "Branch",
                    "Create branch (Ctrl+B)",
                )
                .shortcut("Control+B")
                .on_click(action(gitaverse_ui_model::AppStore::new_branch_here)),
            )
            .child(
                ToolButton::new("stash", IconName::Inventory2, "Stash", "Stash all changes")
                    .on_click(action(gitaverse_ui_model::AppStore::stash)),
            )
            .child(
                ToolButton::new("pop", IconName::Unarchive, "Pop", "Pop latest stash")
                    .on_click(action(gitaverse_ui_model::AppStore::pop_top)),
            )
            .child(separator_vertical(&t))
            .child(
                ToolButton::new(
                    "terminal",
                    IconName::Terminal,
                    "Terminal",
                    "Open in terminal (Ctrl+`)",
                )
                .shortcut("Control+`")
                .words_from(metrics::layout::ALL_WORDS_FROM)
                .on_click(action(gitaverse_ui_model::AppStore::open_terminal)),
            )
            .child(
                ToolButton::new(
                    "imagination",
                    IconName::Edit,
                    "Imagination",
                    IMAGINATION_TITLE,
                )
                .shortcut(imagination::OPEN_ARIA_KEYS)
                .on_click(action(gitaverse_ui_model::AppStore::open_imagination)),
            )
            .children(architecture_button(&s, false, &store))
            .child(div().flex_1())
            .child(palette)
            .children(end_buttons)
            .into_any_element()
    }
}
