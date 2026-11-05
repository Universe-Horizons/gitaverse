//! The title bar (TS `components/TitleBar.tsx`): the brand, one tab per repository (with its
//! state dot, `Ctrl N` hint and close button), the new-tab button and the profile switcher.

use gitaverse_ui_model::TabKind;
use gitaverse_ui_theme::metrics::{control, font, frame, radius, space};
use gitaverse_ui_theme::widgets::{FocusRing as _, IconButton, Tab, key_label, tab_list, tooltip};
use gitaverse_ui_theme::{Avatar, Icon, IconName, StoreHandle, Theme, fonts, palette, theme};
use gpui::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Rgba, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
};

use crate::chrome::{PROFILE_INITIALS, PROFILE_NAME, close_tab_label, tab_key, tab_title};
use crate::sizes;

/// The title bar view (TS `TitleBar`).
pub struct TitleBar {
    store: Entity<StoreHandle>,
}

impl TitleBar {
    /// The title bar over the store; it re-renders on every store change.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }
}

/// The colour of a tab's state dot (TS `TAB_DOT`; an Imagination tab's is the accent).
pub fn tab_dot(kind: TabKind, t: &Theme) -> Rgba {
    match kind {
        TabKind::Repo => palette::TAB_DOT_REPO,
        TabKind::Imagination => t.accent,
        TabKind::Loading => t.warn,
        TabKind::Start => t.faint,
    }
}

fn brand(t: &Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::PX8)
        .pr(sizes::BRAND_GAP)
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(control::BRAND_MARK)
                .rounded(radius::ROW)
                .bg(t.accent)
                .text_color(t.ink)
                .font_family(fonts::MONO)
                .font_weight(font::BOLD)
                .text_size(font::LABEL)
                .child("ga"),
        )
        .child(
            div()
                .font_weight(font::SEMIBOLD)
                .text_size(font::BODY)
                .child("Gitaverse"),
        )
}

impl Render for TitleBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let handle = self.store.read(cx);
        let s = handle.state();
        let store = handle.store().clone();
        let t = *theme(cx);

        let tabs: Vec<_> = s
            .tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let id = SharedString::from(format!("repo-tab-{}", tab.id));
                let activate = store.clone();
                let close = store.clone();
                let dot = div()
                    .flex_none()
                    .size(control::TAB_DOT)
                    .rounded_full()
                    .bg(tab_dot(tab.kind, &t));
                let key = div()
                    .flex_none()
                    .font_family(fonts::MONO)
                    .text_size(font::LABEL)
                    .text_color(t.faint)
                    .child(key_label(&tab_key(i)));
                let close_button = IconButton::new(
                    SharedString::from(format!("close-tab-{}", tab.id)),
                    IconName::Close,
                    close_tab_label(tab),
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    close.close_tab(i);
                });
                div()
                    .id(SharedString::from(format!("repo-tab-tip-{}", tab.id)))
                    .flex()
                    .min_w_0()
                    .tooltip(tooltip(tab_title(tab)))
                    .child(
                        Tab::new(id, tab.name.clone())
                            .active(i == s.active)
                            .leading(dot)
                            .trailing(key)
                            .trailing(close_button)
                            .on_click(move |_, _, _| activate.activate_tab(i)),
                    )
            })
            .collect();

        let new_tab = store.clone();
        let shortcuts = store;
        div()
            .id("titlebar")
            .flex()
            .flex_none()
            .items_stretch()
            .gap(space::PX2)
            .h(frame::TITLEBAR)
            .pl(space::PX14)
            .pr(space::PX10)
            .bg(t.panel)
            .border_b_1()
            .border_color(t.line)
            .text_color(t.text)
            .font_family(fonts::SANS)
            .whitespace_nowrap()
            .overflow_hidden()
            .min_w_0()
            .child(brand(&t))
            .child(tab_list("repo-tabs", "Repositories").children(tabs))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .ml(space::PX4)
                    .child(
                        IconButton::new("new-tab", IconName::Add, "New tab")
                            .title("New tab (Ctrl+T)")
                            .size(gitaverse_ui_theme::metrics::icon::TOOLBAR)
                            .color(t.muted)
                            .shortcut("Control+T")
                            .on_click(move |_, _, _| new_tab.new_tab()),
                    ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("profile")
                    .debug_selector(|| "profile".to_owned())
                    .role(Role::Button)
                    .aria_label(PROFILE_NAME)
                    .flex()
                    .flex_none()
                    .self_center()
                    .items_center()
                    .gap(space::PX8)
                    .h(control::PROFILE_HEIGHT)
                    .pl(space::PX4)
                    .pr(space::PX10)
                    .rounded(radius::DIALOG)
                    .border_1()
                    .border_color(t.line)
                    .bg(t.surface)
                    .text_color(t.text)
                    .text_size(font::CODE)
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_ring(&t)
                    .child(
                        Avatar::new(PROFILE_INITIALS, palette::AUTHOR_COLORS[0])
                            .size(sizes::PROFILE_AVATAR)
                            .font_size(sizes::PROFILE_AVATAR_FONT),
                    )
                    .child(PROFILE_NAME)
                    .child(Icon::new(IconName::ExpandMore).color(t.muted))
                    .on_click(move |_, _, _| shortcuts.open_shortcuts()),
            )
    }
}
