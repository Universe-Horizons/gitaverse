//! Gitaverse UI: the title bar, toolbar, status bar, operation banner and side panels.
//!
//! Port of the React components below (rust-port-plan.md §2, wave 6). The views render from
//! `gitaverse_ui_model::AppState` through `gitaverse_ui_theme::StoreHandle`, call the store's
//! actions, and take every colour, font and metric from `gitaverse_ui_theme`
//! (rust-coding-standards.md §15).
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `src/components/TitleBar.tsx` | [`TitleBar`] (tabs, profile button); titles in [`chrome`] |
//! | `src/components/Toolbar.tsx` | [`Toolbar`] (undo/redo, fetch, pull with modes, push, branch, stash, pop, terminal, palette trigger) |
//! | `src/components/StatusBar.tsx` | [`StatusBar`] (operation progress and Cancel, theme cycling); texts in [`chrome::status_model`] |
//! | `src/components/RebaseBanner.tsx` | [`RebaseBanner`] (the demo rebase and the operation banner); [`chrome::banner_model`] |
//! | `src/components/panels/LeftPanel.tsx` | [`LeftPanel`] (branches in folders, remotes, pull requests, tags, stashes, worktrees, submodules; filter, collapse, hide/solo); the tree in [`tree`] |
//! | `src/components/panels/RightPanel.tsx` | [`RightPanel`] (commit details, working changes and commit form, conflict summary, pull request); [`details`] |
//! | (new) the changed-files tree and composition bar (change map, board A) | [`changed_files::ChangedFiles`], the composition bar |
//! | (new) a folder without git: its folder home (F-028) | [`FolderHomeView`]; the toolbar and status bar of a folder tab |
//! | (new) the repositories below a folder tab's folder (F-195) | [`FolderRepoList`], under the folder home's cards |
//!
//! What the TS components computed inline (labels, counts, the tree, the panel mode) is in the
//! pure modules [`chrome`], [`tree`] and [`details`], unit-tested without a window
//! (rust-coding-standards.md §15.1); the views lay it out and wire events to store actions.
//! `gitaverse-desktop` composes the views into the window (title bar, toolbar, banner, the
//! split pane with the left panel, the main column and the right panel, status bar); see
//! `PARITY.md` for what it must wire (theme changes, closing menus, the panel clock).
//!
//! Status: ported (wave 6). The whole-window cases of `App.test.tsx` and `AppReal.test.tsx`
//! this crate owns are GPUI view tests in `tests/views.rs` and `tests/views_real.rs`.

pub mod changed_files;
pub mod chrome;
mod composition_bar;
pub mod details;
mod elements;
pub mod folder_home;
pub mod folder_repos;
pub mod left_panel;
pub mod rebase_banner;
pub mod right_panel;
mod sizes;
pub mod status_bar;
#[cfg(test)]
mod test_util;
pub mod title_bar;
pub mod toolbar;
pub mod tree;

pub use crate::changed_files::ChangedFiles;
pub use crate::folder_home::FolderHomeView;
pub use crate::folder_repos::FolderRepoList;
pub use crate::left_panel::LeftPanel;
pub use crate::rebase_banner::RebaseBanner;
pub use crate::right_panel::{PanelClock, RightPanel};
pub use crate::status_bar::StatusBar;
pub use crate::title_bar::TitleBar;
pub use crate::toolbar::Toolbar;
