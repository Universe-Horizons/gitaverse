//! What the rows at the top of the bottom pane show by their own width (Rust addition): the
//! panels beside the pane can have any width, so the window's says little.

use gpui::{Pixels, px};

/// "Analyse with Claude" is written out from this width on; below it the button is its icon.
pub(crate) const ANALYSE_WORDS_FROM: Pixels = px(600.0);
/// Every tab is a word from this width on; below it only the open tab is.
pub(crate) const TAB_WORDS_FROM: Pixels = px(460.0);
/// The diff's header names what it compares, and its chips have words, from this width on.
pub(crate) const DIFF_WORDS_FROM: Pixels = px(700.0);
/// The merge tool's header has one row from this width on, two below it.
pub(crate) const MERGE_ONE_ROW_FROM: Pixels = px(760.0);
/// "Raw diff" is written out from this width on.
pub(crate) const RAW_WORDS_FROM: Pixels = px(460.0);
