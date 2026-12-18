//! The folder home (Rust addition, F-028): what a folder tab shows in place of the graph and
//! the side panels, for a folder that is not a git repository.
//!
//! A header line (`<path> · not a git repository`) and three cards, each one button:
//!
//! - **Imagination**: how many drawings the folder's `.imagination/` holds and when one was
//!   last saved, with up to three thumbnails (each drawing's `preview.png`), and "Open
//!   sketchbook" (its Imagination tab).
//! - **Initialize git**: "Initialize git…" (the "Initialize git repository" dialog).
//! - **Files here**: how many files and folders it holds, and "Reveal folder" (the system's
//!   file browser).
//!
//! While the folder is read a status line says so; when it cannot be read the error is shown
//! and the cards stay. The texts are pure functions, unit-tested below.
//!
//! Under the cards, in the same column, the repositories found below the folder
//! ([`FolderRepoList`], F-195); once there is one, the column is aligned to the top so the list
//! has room.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_ui_model::demo::relative_date;
use gitaverse_ui_model::init::{FolderHome, FolderSummary};
use gitaverse_ui_model::{AppState, AppStore};
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{FocusRing as _, announced, labelled, static_text};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, Theme, fonts, theme};
use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img,
    prelude::FluentBuilder as _,
};

use crate::folder_repos::FolderRepoList;
use crate::sizes;

/// The Imagination card's button name.
pub const OPEN_SKETCHBOOK: &str = "Open sketchbook";
/// The Initialize card's button name.
pub const INITIALIZE_GIT: &str = "Initialize git…";
/// The Files card's button name.
pub const REVEAL_FOLDER: &str = "Reveal folder";
/// The Initialize card's text.
pub const INITIALIZE_TEXT: &str = "Track versions of your drawings, then push them anywhere.";
/// A drawing's thumbnail, beside its `drawing.json` (Imagination's storage layout).
const PREVIEW_FILE: &str = "preview.png";
/// The status line while the folder is read.
pub const READING_FOLDER: &str = "Reading the folder…";

/// What the header says after the path.
const HEADER_SUFFIX: &str = " · not a git repository";

/// The header line: `<path> · not a git repository`.
pub fn folder_header(path: &str) -> String {
    format!("{path}{HEADER_SUFFIX}")
}

/// `n thing` or `n things`.
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The Imagination card's line: `No drawings yet`, or `3 drawings · edited today`.
pub fn drawings_text(summary: Option<&FolderSummary>, now_ms: i64) -> String {
    let Some(s) = summary else {
        return "Drawings in this folder".to_owned();
    };
    if s.drawings == 0 {
        return "No drawings yet".to_owned();
    }
    let drawings = count(s.drawings, "drawing", "drawings");
    match s.last_edited_ms {
        Some(ms) => {
            let when = match relative_date(ms, now_ms).as_str() {
                "just now" => "today".to_owned(),
                other => other.to_owned(),
            };
            format!("{drawings} · edited {when}")
        }
        None => drawings,
    }
}

/// The Files card's line: `12 files, 2 folders. Open in the system file browser.`
pub fn files_text(summary: Option<&FolderSummary>) -> String {
    match summary {
        Some(s) => format!(
            "{}, {}. Open in the system file browser.",
            count(s.files, "file", "files"),
            count(s.folders, "folder", "folders")
        ),
        None => "Open in the system file browser.".to_owned(),
    }
}

/// The folder home view over the store; it shows the active folder tab's home.
pub struct FolderHomeView {
    store: Entity<StoreHandle>,
    repos: Entity<FolderRepoList>,
}

impl FolderHomeView {
    /// The view over the store; it re-renders on every store change.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let repos = cx.new(|cx| FolderRepoList::new(store.clone(), cx));
        Self { store, repos }
    }

    /// The Repositories section under the cards.
    pub fn repos(&self) -> &Entity<FolderRepoList> {
        &self.repos
    }
}

/// One card: a button named `name`, described by its title and text, with `extra` between the
/// text and the action line.
#[allow(
    clippy::too_many_arguments,
    reason = "the card's parts, each one argument"
)]
fn home_card(
    id: &'static str,
    icon: IconName,
    title: &'static str,
    text: String,
    name: &'static str,
    extra: Option<AnyElement>,
    t: &Theme,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let description = format!("{title}. {text}");
    div()
        .id(ElementId::Name(SharedString::new_static(id)))
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label(name)
        .aria_description(description)
        .flex_1()
        .min_w(sizes::FOLDER_CARD_MIN)
        .flex()
        .flex_col()
        .gap(space::PX8)
        .p(space::PX16)
        .rounded(radius::CARD)
        .border_1()
        .border_color(t.line2)
        .bg(t.panel)
        .cursor_pointer()
        .hover(|st| st.border_color(t.accent))
        .tab_index(0)
        .focus_ring(t)
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::PX8)
                .child(
                    Icon::new(icon)
                        .size(sizes::FOLDER_CARD_ICON)
                        .color(t.accent),
                )
                .child(
                    div()
                        .text_size(font::BODY)
                        .font_weight(font::SEMIBOLD)
                        .child(title),
                ),
        )
        .child(
            div()
                .text_size(font::SMALL)
                .text_color(t.muted)
                .whitespace_normal()
                .child(text),
        )
        .children(extra)
        .child(div().flex_1())
        .child(
            div()
                .text_size(font::UI)
                .font_weight(font::MEDIUM)
                .text_color(t.accent)
                .child(name),
        )
        .on_click(move |_, window, cx| on_click(window, cx))
        .into_any_element()
}

/// Up to three drawing thumbnails (each drawing's `preview.png`, read by GPUI's image loader;
/// a missing one leaves its frame empty).
fn thumbnails(folder: &str, recent: &[String], t: &Theme) -> Option<AnyElement> {
    if recent.is_empty() {
        return None;
    }
    let frames = recent.iter().take(3).map(|rel| {
        let preview: PathBuf = Path::new(folder).join(rel).with_file_name(PREVIEW_FILE);
        div()
            .flex_1()
            .min_w_0()
            .h(sizes::FOLDER_THUMB_HEIGHT)
            .rounded(radius::FIELD)
            .overflow_hidden()
            .border_1()
            .border_color(t.line)
            .bg(t.surface)
            .child(img(preview).size_full().object_fit(ObjectFit::Cover))
    });
    Some(
        div()
            .flex()
            .gap(space::PX6)
            .children(frames)
            .into_any_element(),
    )
}

impl Render for FolderHomeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let handle = self.store.read(cx);
        let s = handle.state();
        let store = Arc::clone(handle.store());
        let t = *theme(cx);
        let Some(path) = s.active_folder().map(str::to_owned) else {
            return div().into_any_element();
        };
        render_home(&s, &store, &path, &t, self.repos.clone().into_any_element())
    }
}

/// The folder home of `path`, with the Repositories section `repos` under the cards.
fn render_home(
    s: &AppState,
    store: &Arc<AppStore>,
    path: &str,
    t: &Theme,
    repos: AnyElement,
) -> AnyElement {
    let top = s.folder_repos.get(path).is_some_and(|r| !r.rows.is_empty());
    let home = s.folder_homes.get(path);
    let summary = home.and_then(|h| h.summary.as_ref());
    let loading = home.is_none_or(|h: &FolderHome| h.summary.is_none() && h.error.is_none());
    let error = home.and_then(|h| h.error.clone());
    let header = folder_header(path);

    let sketchbook = {
        let store = Arc::clone(store);
        home_card(
            "folder-card-imagination",
            IconName::Edit,
            "Imagination",
            drawings_text(summary, store.now_ms()),
            OPEN_SKETCHBOOK,
            summary.and_then(|sm| thumbnails(path, &sm.recent, t)),
            t,
            move |_, _| store.open_imagination(),
        )
    };
    let init = {
        let store = Arc::clone(store);
        home_card(
            "folder-card-init",
            IconName::AddBox,
            "Initialize git",
            INITIALIZE_TEXT.to_owned(),
            INITIALIZE_GIT,
            None,
            t,
            move |_, _| store.init_active(),
        )
    };
    let files = {
        let folder = PathBuf::from(path);
        home_card(
            "folder-card-files",
            IconName::FolderOpen,
            "Files here",
            files_text(summary),
            REVEAL_FOLDER,
            None,
            t,
            move |_, cx| cx.open_with_system(&folder),
        )
    };
    let status = if loading {
        Some(announced(
            static_text("folder-home-loading", READING_FOLDER)
                .role(Role::Status)
                .debug_selector(|| "folder-home-loading".to_owned())
                .text_size(font::SMALL)
                .text_color(t.muted),
            false,
        ))
    } else {
        error.map(|e| {
            let text = format!("Could not read this folder: {e}");
            announced(
                static_text("folder-home-error", text)
                    .role(Role::Alert)
                    .debug_selector(|| "folder-home-error".to_owned())
                    .text_size(font::SMALL)
                    .text_color(t.del),
                true,
            )
        })
    };
    div()
        .id("folder-home")
        .debug_selector(|| "folder-home".to_owned())
        .role(Role::Main)
        .aria_label(format!("{}, folder", gitaverse_ui_model::folder_name(path)))
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .map(|d| {
            if top {
                d.justify_start()
            } else {
                d.justify_center()
            }
        })
        .overflow_y_scroll()
        .p(space::PX24)
        .child(
            div()
                .w_full()
                .max_w(sizes::FOLDER_HOME_WIDTH)
                .flex()
                .flex_col()
                .gap(space::PX14)
                .child(
                    // The path gives way (ellipsis) before the words after it.
                    labelled("folder-home-header", header.clone())
                        .debug_selector({
                            let header = header.clone();
                            move || format!("folder-home-header:{header}")
                        })
                        .flex()
                        .justify_center()
                        .min_w_0()
                        .font_family(fonts::MONO)
                        .text_size(font::LABEL)
                        .text_color(t.muted)
                        .child(div().min_w_0().truncate().child(path.to_owned()))
                        .child(div().flex_none().child(HEADER_SUFFIX)),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(space::PX10)
                        .child(sketchbook)
                        .child(init)
                        .child(files),
                )
                .children(status.map(|st| div().flex().justify_center().child(st)))
                .child(repos),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;

    fn summary(drawings: usize, last: Option<i64>) -> FolderSummary {
        FolderSummary {
            files: 12,
            folders: 2,
            drawings,
            last_edited_ms: last,
            ..FolderSummary::default()
        }
    }

    #[test]
    fn the_header_says_the_folder_is_not_a_repository() {
        assert_eq!(
            folder_header("/home/ana/art"),
            "/home/ana/art · not a git repository"
        );
    }

    #[test]
    fn the_imagination_card_counts_drawings_and_says_when_one_was_edited() {
        let now = 100 * DAY;
        assert_eq!(drawings_text(None, now), "Drawings in this folder");
        assert_eq!(
            drawings_text(Some(&summary(0, None)), now),
            "No drawings yet"
        );
        assert_eq!(
            drawings_text(Some(&summary(3, Some(now - 1000))), now),
            "3 drawings · edited today"
        );
        assert_eq!(
            drawings_text(Some(&summary(1, Some(now - DAY))), now),
            "1 drawing · edited yesterday"
        );
        assert_eq!(
            drawings_text(Some(&summary(2, Some(now - 5 * DAY))), now),
            "2 drawings · edited 5 days ago"
        );
        assert_eq!(drawings_text(Some(&summary(2, None)), now), "2 drawings");
    }

    #[test]
    fn the_files_card_counts_files_and_folders() {
        assert_eq!(
            files_text(Some(&summary(0, None))),
            "12 files, 2 folders. Open in the system file browser."
        );
        let one = FolderSummary {
            files: 1,
            folders: 1,
            ..FolderSummary::default()
        };
        assert_eq!(
            files_text(Some(&one)),
            "1 file, 1 folder. Open in the system file browser."
        );
        assert_eq!(files_text(None), "Open in the system file browser.");
    }
}
