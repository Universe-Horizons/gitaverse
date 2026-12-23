//! Sizes the TS components wrote inline (`style={{ ... }}`) rather than in `app.css`, named
//! after where they come from. The stylesheet's own sizes are `gitaverse_ui_theme::metrics`.

use gpui::{Pixels, px};

/// `TitleBar.tsx`: the profile avatar (`size={20}`).
pub(crate) const PROFILE_AVATAR: Pixels = px(20.0);
/// `TitleBar.tsx`: the profile avatar's initials (`fontSize={9}`).
pub(crate) const PROFILE_AVATAR_FONT: Pixels = px(9.0);
/// The profile button's warning dot while the git name or email is missing (Rust addition).
pub(crate) const PROFILE_WARN_DOT: Pixels = px(6.0);
/// The widest the profile button's name grows before it is truncated (Rust addition).
pub(crate) const PROFILE_NAME_MAX: Pixels = px(200.0);
/// `.brand` right padding.
pub(crate) const BRAND_GAP: Pixels = px(16.0);
/// `.palette-trigger`: `flex: 0 1 340px`.
pub(crate) const PALETTE_TRIGGER_BASIS: Pixels = px(340.0);
/// `.palette-trigger`: `min-width: 84px`.
pub(crate) const PALETTE_TRIGGER_MIN: Pixels = px(84.0);
/// `Toolbar.tsx`: the pull menu (`top: 36, width: 280`).
pub(crate) const PULL_MENU_TOP: Pixels = px(36.0);
/// The pull menu width.
pub(crate) const PULL_MENU_WIDTH: Pixels = px(280.0);
/// `Toolbar.tsx`: the palette trigger's search glyph (`size={17}`).
pub(crate) const PALETTE_ICON: Pixels = px(17.0);
/// `StatusBar.tsx`: the progress bar (`width: 120`).
pub(crate) const STATUS_PROGRESS: Pixels = px(120.0);
/// `.statusbar` gap.
pub(crate) const STATUS_GAP: Pixels = px(16.0);
/// `.banner` gap.
pub(crate) const BANNER_GAP: Pixels = px(14.0);
/// `LeftPanel.tsx` `TreeRow`: the row glyph (`size={15}`).
pub(crate) const TREE_ICON: Pixels = px(15.0);
/// The letters of a branch that a worktree's row must have room for; with less it is not shown
/// (Rust addition).
pub(crate) const WORKTREE_BRANCH_LETTERS: usize = 12;
/// The width of a letter of Geist Mono, in font sizes.
pub(crate) const MONO_ADVANCE: f32 = 0.6;
/// The dot before a worktree's number of changed files (Rust addition).
pub(crate) const CHANGES_DOT: Pixels = px(6.0);
/// `LeftPanel.tsx`: a hidden lane's row (`opacity: 0.45`).
pub(crate) const DIM_OPACITY: f32 = 0.45;
/// `RightPanel.tsx`: the lane dot in the commit header (`width: 8, height: 8`).
pub(crate) const LANE_DOT: Pixels = px(8.0);
/// `RightPanel.tsx`: the author avatar (`size={30} fontSize={10}`).
pub(crate) const AUTHOR_AVATAR: Pixels = px(30.0);
/// The author avatar's initials.
pub(crate) const AUTHOR_AVATAR_FONT: Pixels = px(10.0);
/// `RightPanel.tsx`: comment avatars (`size={24} fontSize={8.5}`).
pub(crate) const COMMENT_AVATAR: Pixels = px(24.0);
/// Comment avatar initials.
pub(crate) const COMMENT_AVATAR_FONT: Pixels = px(8.5);
/// `RightPanel.tsx`: the glow of the churn star (`0 0 14px 2px`).
pub(crate) const STAR_GLOW_BLUR: Pixels = px(14.0);
/// The spread of the churn star's glow.
pub(crate) const STAR_GLOW_SPREAD: Pixels = px(2.0);
/// The alpha of the churn star's glow (TS `${laneColor}66`).
pub(crate) const STAR_GLOW_ALPHA: f32 = 0.4;
/// `RightPanel.tsx`: the files bar under the commit header (`height: 36`).
pub(crate) const FILES_BAR: Pixels = px(36.0);
/// The left panel shows how each branch stands to its remote, and every row's buttons, from
/// this width on (Rust addition).
pub(crate) const TREE_DETAILS_FROM: Pixels = px(200.0);
/// Above the first row of each mode of the right panel (Rust addition: one number for all, so
/// that the hide button is level with every one of them).
pub(crate) const HEAD_TOP: Pixels = px(14.0);
/// The height of that row (`control::PILL_HEIGHT`, the SHA button's).
pub(crate) const HEAD_ROW: Pixels = px(22.0);
/// The hide buttons in the top right corners of the side panels: in the middle of the left
/// panel's filter and of the right panel's first row (Rust addition).
pub(crate) const HIDE_BUTTON_TOP: Pixels = px(15.0);
/// Their distance from the panel's edge.
pub(crate) const HIDE_BUTTON_RIGHT: Pixels = px(10.0);
/// The room the first row of each mode leaves for it, from the panel's edge.
pub(crate) const HIDE_BUTTON_ROOM: Pixels = px(38.0);
/// The author avatar of a folded commit's row (Rust addition).
pub(crate) const FOLDED_AVATAR: Pixels = px(18.0);
/// Its initials.
pub(crate) const FOLDED_AVATAR_FONT: Pixels = px(8.0);
/// `RightPanel.tsx`: the clean working copy note (`margin: 24px 8px`, `padding: 20`).
pub(crate) const CLEAN_NOTE_MARGIN: Pixels = px(24.0);
/// `RightPanel.tsx`: the summary input (`height: 34`).
pub(crate) const SUMMARY_HEIGHT: Pixels = px(34.0);
/// `RightPanel.tsx`: the description (`height: 64`).
pub(crate) const DESCRIPTION_HEIGHT: Pixels = px(64.0);
/// The description's line height (TS `lineHeight: 1.5`), for its wrapped placeholder.
pub(crate) const DESCRIPTION_LINE_HEIGHT: f32 = 1.5;
/// `RightPanel.tsx`: the guide bar under the summary (`height: 2`).
pub(crate) const GUIDE_HEIGHT: Pixels = px(2.0);
/// `RightPanel.tsx`: the PR state pill (`height: 22`, `borderRadius: 11`).
pub(crate) const PR_PILL_HEIGHT: Pixels = px(22.0);
/// `RightPanel.tsx`: the conflict panel's padding and gap (`padding: 16`, `gap: 14`).
pub(crate) const CONFLICT_GAP: Pixels = px(14.0);
/// `RightPanel.tsx`: the copy glyph of the SHA button (`size={13}`).
pub(crate) const SHA_COPY_ICON: Pixels = px(13.0);
/// `RightPanel.tsx`: the reply field and Comment button (`height: 32`).
pub(crate) const REPLY_HEIGHT: Pixels = px(32.0);
/// `RightPanel.tsx`: the dimmed shortcut hint on the commit button (`opacity: 0.7`).
pub(crate) const HINT_OPACITY: f32 = 0.7;
/// `RightPanel.tsx`: the line height of notes and comments (`lineHeight: 1.5`).
pub(crate) const NOTE_LINE_HEIGHT: f32 = 1.5;
/// The folder home's column (Rust addition): its three cards side by side.
pub(crate) const FOLDER_HOME_WIDTH: Pixels = px(760.0);
/// A folder home card's narrowest width before the cards wrap.
pub(crate) const FOLDER_CARD_MIN: Pixels = px(200.0);
/// A drawing thumbnail on the folder home's Imagination card.
pub(crate) const FOLDER_THUMB_HEIGHT: Pixels = px(48.0);
/// The folder home cards' glyph.
pub(crate) const FOLDER_CARD_ICON: Pixels = px(22.0);
/// A repository's branch pill on the folder home (F-195): the graph's ref pill height,
/// `metrics::pill::HEIGHT` of `gitaverse-ui-graph` (`.ref-pill { height: 15px }`), which this
/// crate may not depend on.
pub(crate) const BRANCH_PILL_HEIGHT: Pixels = px(15.0);
/// The columns of a repository row (Rust addition, ui-spec §1), in steps of the theme's
/// `space::PX12` ([`FOLDER_REPO_COLUMN_STEP`]): every row puts its path, chips, branch, state
/// and age at the same x, and the last commit takes what is left. In the 760 px column
/// ([`FOLDER_HOME_WIDTH`]) that leaves the last commit 145 px when no row has a kind's chip,
/// 97 px with `bare` or `link` and 73 px with `worktree` or `submodule`.
pub(crate) const FOLDER_REPO_COLUMN_STEP: Pixels = gitaverse_ui_theme::metrics::space::PX12;
/// The relative path's column, in [`FOLDER_REPO_COLUMN_STEP`]s (144 px).
pub(crate) const FOLDER_REPO_PATH_STEPS: f32 = 12.0;
/// The chips of a repository row, as wide as each one draws: one word in Geist at `font::PILL`
/// in a pill [`BRANCH_PILL_HEIGHT`] high with 5 px of padding and a 1 px border, `open` (in
/// Semibold) with its check, rounded up: the wider of the font's advances (`submodule` 60.8 px,
/// `worktree` 52.4, `open` 46.5, `bare` 31.8, `link` 28) and the test text system's, which the
/// view tests measure. The chips' column is always drawn, in whole steps:
/// `open` and the widest kind's chip (`worktree`, `submodule`, `bare`, `link`) of any row
/// listed, open now or not, so it never moves when a tab opens; only a row with three chips
/// lets its kind's chip give way.
pub(crate) const FOLDER_REPO_CHIP_OPEN: Pixels = px(47.0);
/// The `worktree` chip.
pub(crate) const FOLDER_REPO_CHIP_WORKTREE: Pixels = px(58.0);
/// The `submodule` chip.
pub(crate) const FOLDER_REPO_CHIP_SUBMODULE: Pixels = px(64.0);
/// The `bare` chip.
pub(crate) const FOLDER_REPO_CHIP_BARE: Pixels = px(35.0);
/// The `link` chip.
pub(crate) const FOLDER_REPO_CHIP_LINK: Pixels = px(35.0);
/// Between two chips.
pub(crate) const FOLDER_REPO_CHIP_GAP: Pixels = gitaverse_ui_theme::metrics::space::PX4;
/// The branch's column, in steps (108 px: `(detached a1b2c3d)` fits).
pub(crate) const FOLDER_REPO_BRANCH_STEPS: f32 = 9.0;
/// The state's column (`● 3 changed ↑2`), in steps (108 px). Every state starts with a dot, so
/// the words line up. Ahead and behind keep their width; the words give way, and the state's
/// tooltip says them in full whenever they are not `clean` (`● merge in progress · 3 changed`
/// does not fit).
pub(crate) const FOLDER_REPO_STATE_STEPS: f32 = 9.0;
/// The last commit's age, right-aligned, in steps (72 px: `11 months ago` fits).
pub(crate) const FOLDER_REPO_AGE_STEPS: f32 = 6.0;
/// A repository row's services line: one caption line (10.5 px, 14 px of line) that every row
/// with a line has under its 28 px row. The list's virtualisation takes a height per row, so
/// only the rows that have a line are taller (Rust addition).
pub(crate) const FOLDER_REPO_LINE_HEIGHT: Pixels = px(14.0);
/// A repository row's top and bottom border together (1 px each): the row's own content is
/// `row::FILE` less this.
pub(crate) const FOLDER_REPO_BORDERS: Pixels = px(2.0);
/// The side of the small square before a group of a services line (ui-spec.md section 12).
pub(crate) const FOLDER_REPO_SQUARE: Pixels = px(8.0);
/// The folder home's repository filter (Rust addition).
pub(crate) const FOLDER_REPOS_FILTER_WIDTH: Pixels = px(200.0);
/// The rows the folder home's repository list shows before it scrolls (Rust addition).
pub(crate) const FOLDER_REPOS_LIST_ROWS: usize = 14;
/// The tallest the repository list grows: [`FOLDER_REPOS_LIST_ROWS`] rows of 28 px
/// (`metrics::row::FILE`).
pub(crate) const FOLDER_REPOS_LIST_HEIGHT: Pixels = px(392.0);
