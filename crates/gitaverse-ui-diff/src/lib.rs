//! Gitaverse UI: the diff view and the merge tool.
//!
//! Port of the React components below (rust-port-plan.md §2, wave 6). The views render from
//! `gitaverse_ui_model::AppState` through `gitaverse_ui_theme::StoreHandle`, call the store's
//! actions, and take every colour, font and metric from `gitaverse_ui_theme`
//! (rust-coding-standards.md §15). What the TS components computed inline (the rows of the
//! diff, the header texts, the panes and labels of the merge tool) are pure functions in
//! [`rows`] and [`panes`], tested without a window.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `src/components/diff/DiffView.tsx` | [`DiffView`] (unified and split, word-level highlights, Stage/Unstage/Discard per hunk, line selection and Stage lines, whitespace toggle), [`rows`] |
//! | (new) "Analyse with Claude" (ADR-0007) | [`AnalysisPane`]: the bottom pane's tabs, boards B (impact map), C (gained / lost) and D (review tour), status cards and footer, in [`analysis`] |
//! | (new) the pictures of a changed drawing or PNG image (Imagination) | [`DiffView::set_drawing_renderer`], [`pictures`] |
//! | `src/components/diff/MergeTool.tsx` | [`MergeTool`] (current, base and incoming panes, one checkbox per conflict, take all, output with conflict markers, Mark resolved), [`panes`] |
//!
//! `gitaverse-desktop` puts one of the two views in the window's bottom pane (TS `App.tsx`:
//! the merge tool while `bottom` is `merge` and a rebase is stopped, the diff otherwise). The
//! pane must be a flex column that gives the view its full size; the diff view positions its
//! floating bar against it.

pub mod analysis;
mod chip;
mod diff_view;
mod merge_tool;
pub mod panes;
pub mod pictures;
pub mod rows;
mod sizes;

pub use crate::analysis::AnalysisPane;
pub use crate::diff_view::DiffView;
pub use crate::merge_tool::MergeTool;
