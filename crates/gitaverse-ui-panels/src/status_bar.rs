//! The status bar (TS `components/StatusBar.tsx`): the checked-out branch with ahead/behind,
//! the operation in progress, a running operation's progress (with Cancel in the demo), a note
//! when live updates are degraded, the repository path or the demo's notes, the theme switch and the shortcuts link.
//! A folder tab (a folder without git, Rust addition) shows its path, "● Not a git repository"
//! in the warning colour, the repositories found below it (`· 12 repositories`, F-195) and an
//! "Initialize…" link instead of the branch and the operation.

use gitaverse_ui_theme::metrics::{font, frame, space};
use gitaverse_ui_theme::widgets::{Button, Progress, key_label, labelled, static_text, tooltip};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, fonts, theme};
use gpui::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
};

use std::sync::Arc;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::folder_repos::status_bar_suffix;
use gitaverse_ui_model::init::NOT_A_REPOSITORY;

use crate::chrome::{SHORTCUTS_LINK, status_model, theme_label};
use crate::elements::LinkButton;
use crate::sizes;

/// The status bar view (TS `StatusBar`).
pub struct StatusBar {
    store: Entity<StoreHandle>,
}

impl StatusBar {
    /// The status bar over the store; it re-renders on every store change.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }
}

impl Render for StatusBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let handle = self.store.read(cx);
        let s = handle.state();
        let store = handle.store().clone();
        let t = *theme(cx);
        if let Some(folder) = s.active_folder() {
            let count = s.folder_repos.get(folder).and_then(status_bar_suffix);
            return folder_status(folder, count, &store, &t).into_any_element();
        }
        let m = status_model(&s);

        // Read as one line: "Branch develop, ↑1 ↓0".
        let branch_name = match &m.ahead_behind {
            Some(ab) => format!("Branch {}, {ab}", m.branch),
            None => format!("Branch {}", m.branch),
        };
        let branch = labelled("status-branch", branch_name)
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PX5)
            .text_color(t.text)
            .child(Icon::new(IconName::ForkRight).size(gitaverse_ui_theme::metrics::icon::SMALL))
            .child(m.branch.clone())
            .when_some(m.ahead_behind.clone(), |d, ab| {
                d.child(div().font_family(fonts::MONO).text_color(t.muted).child(ab))
            });

        let operation = {
            let text = m.operation;
            static_text("status-operation", text)
                .flex_none()
                .debug_selector(move || format!("status-operation:{text}"))
                .text_color(if m.busy { t.warn } else { t.muted })
        };

        let progress = m.progress.clone().map(|p| {
            let label = p.label.clone();
            let cancel = store.clone();
            div()
                .id("status-progress")
                .debug_selector(move || format!("status-progress:{label}"))
                .role(Role::Status)
                .aria_label(p.label.clone())
                .flex()
                .flex_none()
                .items_center()
                .gap(space::PX8)
                .text_color(t.text)
                .child(p.label.clone())
                .child(Progress::new(
                    "status-progress-bar",
                    p.pct.map(|n| {
                        #[expect(clippy::cast_precision_loss, reason = "a percentage")]
                        let pct = n as f32;
                        pct
                    }),
                    sizes::STATUS_PROGRESS,
                ))
                .when_some(p.pct, |d, pct| {
                    d.child(div().font_family(fonts::MONO).child(format!("{pct}%")))
                })
                .when(p.cancellable, |d| {
                    d.child(
                        Button::new("status-cancel", "Cancel")
                            .ghost()
                            .small()
                            .on_click(move |_, _, _| cancel.cancel_op()),
                    )
                })
        });

        let live = m.live_note.clone().map(|(text, tip)| {
            static_text("status-live", text)
                .flex_none()
                .debug_selector(move || format!("status-live:{text}"))
                .text_color(t.warn)
                .tooltip(tooltip(tip))
        });

        let right = match (&m.path, &m.demo_notes) {
            (Some(path), _) => static_text("status-path", path.clone())
                .debug_selector({
                    let path = path.clone();
                    move || format!("status-path:{path}")
                })
                .min_w_0()
                .truncate()
                .tooltip(tooltip(path.clone()))
                .into_any_element(),
            (None, Some((fetch, lfs))) => div()
                .flex()
                .gap(sizes::STATUS_GAP)
                .child(static_text("status-fetch", fetch.clone()))
                .child(static_text("status-lfs", *lfs))
                .into_any_element(),
            (None, None) => div().into_any_element(),
        };

        let (theme_link, keys_link) = window_links(&store, m.theme);
        status_frame(&t)
            .child(branch)
            .child(operation)
            .children(progress)
            .children(live)
            .child(div().flex_1())
            .child(right)
            .when_some(m.last_fetch.clone(), |d, last| {
                d.child(static_text("status-last-fetch", last).flex_none())
            })
            .child(theme_link)
            .child(keys_link)
            .into_any_element()
    }
}

/// The status bar's frame (`.statusbar`), a named content-info region.
fn status_frame(t: &gitaverse_ui_theme::Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id("statusbar")
        .role(Role::ContentInfo)
        .aria_label("Status")
        .flex()
        .flex_none()
        .items_center()
        .gap(sizes::STATUS_GAP)
        .h(frame::STATUSBAR)
        .px(space::PX12)
        .bg(t.panel)
        .border_t_1()
        .border_color(t.line)
        .text_size(font::SMALL)
        .text_color(t.muted)
        .font_family(fonts::SANS)
        .whitespace_nowrap()
        .overflow_hidden()
}

/// The theme switch and the shortcuts link, at the end of every status bar.
fn window_links(store: &Arc<AppStore>, theme_label: &'static str) -> (LinkButton, LinkButton) {
    let theme_store = Arc::clone(store);
    let keys_store = Arc::clone(store);
    (
        LinkButton::new("theme", theme_label)
            .icon(IconName::Contrast)
            .title("Cycle theme")
            .on_click(move |_, _, _| theme_store.cycle_theme()),
        LinkButton::new("shortcuts", key_label(SHORTCUTS_LINK))
            .mono()
            .on_click(move |_, _, _| keys_store.open_shortcuts()),
    )
}

/// The status bar of a folder tab: the path, "● Not a git repository", the repositories found
/// below the folder (`· 12 repositories`, when some are) and "Initialize…".
fn folder_status(
    folder: &str,
    count: Option<String>,
    store: &Arc<AppStore>,
    t: &gitaverse_ui_theme::Theme,
) -> gpui::Stateful<gpui::Div> {
    let path = folder.to_owned();
    let init = Arc::clone(store);
    let (theme_link, keys_link) = window_links(store, theme_label(store.state().theme));
    status_frame(t)
        .child(
            static_text("status-path", path.clone())
                .debug_selector({
                    let path = path.clone();
                    move || format!("status-path:{path}")
                })
                .min_w_0()
                .truncate()
                .text_color(t.text)
                .tooltip(tooltip(path)),
        )
        .child(
            labelled("status-no-git", NOT_A_REPOSITORY)
                .role(Role::Status)
                .debug_selector(|| "status-no-git".to_owned())
                .flex_none()
                .text_color(t.warn)
                .child(format!("● {NOT_A_REPOSITORY}")),
        )
        .when_some(count, |d, count| {
            d.child(
                static_text("status-repo-count", format!("· {count}"))
                    .debug_selector(|| "status-repo-count".to_owned())
                    .flex_none()
                    .text_color(t.muted),
            )
        })
        .child(div().flex_1())
        .child(
            LinkButton::new("init", "Initialize…")
                .title("Make this folder a git repository")
                .on_click(move |_, _, _| init.init_active()),
        )
        .child(theme_link)
        .child(keys_link)
}
