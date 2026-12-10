//! The sizes the overlay components set inline in the TS prototype (`style={{ ... }}` in
//! `CommandPalette.tsx`, `Menus.tsx`, `Screens.tsx` and `Modals.tsx`), which `app.css` does not
//! define and `gitaverse_ui_theme::metrics` therefore does not hold. Only this crate uses them
//! (rust-coding-standards.md §15.1); every value is the TSX one, in pixels.

use gpui::{Pixels, px};

/// Dialog widths (`.modal-body` `style.width` of each dialog).
pub mod dialog {
    use super::{Pixels, px};

    /// `ConfirmDialog`.
    pub const CONFIRM: Pixels = px(440.0);
    /// `ForcePushDialog`.
    pub const FORCE_PUSH: Pixels = px(480.0);
    /// `CredentialDialog`.
    pub const CREDENTIAL: Pixels = px(460.0);
    /// `PushUpstreamDialog`.
    pub const PUSH_UPSTREAM: Pixels = px(440.0);
    /// `ResetDialog`.
    pub const RESET: Pixels = px(500.0);
    /// `CheckoutDialog`.
    pub const CHECKOUT: Pixels = px(440.0);
    /// `BranchDialog`.
    pub const BRANCH: Pixels = px(420.0);
    /// `ShortcutsDialog` (wider than TS's 760 px so three columns fit the longer key chips).
    pub const SHORTCUTS: Pixels = px(880.0);
    /// `CloneDialog`.
    pub const CLONE: Pixels = px(540.0);
    /// `PullRequestDialog`.
    pub const PULL_REQUEST: Pixels = px(560.0);
    /// `InteractiveRebaseDialog`.
    pub const INTERACTIVE_REBASE: Pixels = px(880.0);
    /// `.modal-body` gap.
    pub const GAP: Pixels = px(14.0);
    /// The reset and branch dialogs' gap.
    pub const GAP_TIGHT: Pixels = px(12.0);
    /// The shortcut sheet's padding (`20px 22px`): the side padding.
    pub const SHORTCUTS_PADDING_X: Pixels = px(22.0);
    /// The shortcut sheet's gap.
    pub const SHORTCUTS_GAP: Pixels = px(16.0);
    /// The shortcut sheet's column gap (`gap: 18px 24px`): between rows of groups.
    pub const SHORTCUTS_ROW_GAP: Pixels = px(18.0);
    /// The height of the fade at the bottom of the shortcut sheet while more is below.
    pub const SHORTCUTS_FADE: Pixels = px(36.0);
    /// The shortcut sheet's minimum group width (`minmax(220px, 1fr)`).
    pub const SHORTCUTS_GROUP_MIN: Pixels = px(220.0);
    /// The close button glyph of dialog headers (`fontSize: 18`).
    pub const CLOSE_ICON: Pixels = px(18.0);
    /// The branch dialog's name field height (`height: 36`) and the PR title field.
    pub const TALL_FIELD: Pixels = px(36.0);
    /// The PR description height (`height: 110`).
    pub const DESCRIPTION_HEIGHT: Pixels = px(110.0);
    /// The push-upstream remote column (`gridTemplateColumns: '120px 1fr'`).
    pub const REMOTE_COLUMN: Pixels = px(120.0);
    /// The reset choices' and the undo hint's icon (`size={18}`, `size={15}`).
    pub const CHOICE_ICON: Pixels = px(18.0);
    /// `UndoHint` icon.
    pub const UNDO_ICON: Pixels = px(15.0);
    /// The PR target chips: 24 px high, 12 px radius.
    pub const CHIP_HEIGHT: Pixels = px(24.0);
    /// The PR target chips' radius.
    pub const CHIP_RADIUS: Pixels = px(12.0);
    /// The clone dialog's progress bar (`height: 5`).
    pub const CLONE_PROGRESS: Pixels = px(5.0);
    /// "What's new in Gitaverse" (Rust addition, F-148): its width.
    pub const WHATS_NEW: Pixels = px(720.0);
    /// Its greatest height (less on a short window).
    pub const WHATS_NEW_MAX_HEIGHT: Pixels = px(760.0);
    /// The tile behind each note's icon.
    pub const WHATS_NEW_ICON_TILE: Pixels = px(28.0);
    /// Each note's icon.
    pub const WHATS_NEW_ICON: Pixels = px(16.0);
    /// How far Up and Down scroll its list.
    pub const WHATS_NEW_LINE_STEP: Pixels = px(24.0);
    /// The colour chip of a kind in the Export dialog's "Colours" row (ui-spec.md section 9).
    pub const ARCH_KIND_CHIP: Pixels = px(16.0);
    /// The kind's icon on that chip.
    pub const ARCH_KIND_ICON: Pixels = px(12.0);
}

/// The interactive rebase dialog.
pub mod rebase {
    use super::{Pixels, px};

    /// The header's padding (`16px 20px`): vertical.
    pub const HEAD_PADDING_Y: Pixels = px(16.0);
    /// The footer's padding (`14px 20px`): vertical.
    pub const FOOT_PADDING_Y: Pixels = px(14.0);
    /// The sides' padding: horizontal.
    pub const PADDING_X: Pixels = px(20.0);
    /// The reword field height (`height: 26`).
    pub const REWORD_HEIGHT: Pixels = px(26.0);
    /// The `onto` dot of the preview (14 px).
    pub const ONTO_DOT: Pixels = px(14.0);
    /// A planned commit of the preview (16 px circle, 2 px border).
    pub const PLAN_DOT: Pixels = px(16.0);
    /// The edge between preview dots (30 × 2 px).
    pub const PLAN_EDGE: Pixels = px(30.0);
    /// The edge thickness.
    pub const PLAN_EDGE_HEIGHT: Pixels = px(2.0);
    /// The list dot of a planned commit (8 px).
    pub const LIST_DOT: Pixels = px(8.0);
    /// The select's width (fits `reword`).
    pub const SELECT_WIDTH: Pixels = px(76.0);
    /// The share of the left column (`minmax(0,1.25fr) minmax(0,1fr)`).
    pub const LEFT_SHARE: f32 = 1.25 / 2.25;
}

/// The command palette.
pub mod palette {
    use super::{Pixels, px};

    /// The query row's height (`height: 50`).
    pub const HEAD_HEIGHT: Pixels = px(50.0);
    /// The query's font size (`fontSize: 15`).
    pub const QUERY_FONT: Pixels = px(15.0);
    /// The search icon (`size={20}`).
    pub const SEARCH_ICON: Pixels = px(20.0);
    /// The section header padding (`.palette-sec`: `10px 10px 4px`): top.
    pub const SECTION_PADDING_TOP: Pixels = px(10.0);
    /// The empty state's padding (`padding: 24`).
    pub const EMPTY_PADDING: Pixels = px(24.0);
}

/// Context and drop menus.
pub mod menu {
    use super::{Pixels, px};

    /// The drop menu (`width: 330`).
    pub const DROP_WIDTH: Pixels = px(330.0);
    /// The drop menu stays this far from the right edge (`innerWidth - 340`).
    pub const DROP_EDGE_X: Pixels = px(340.0);
    /// The drop menu stays this far from the bottom edge (`innerHeight - 320`).
    pub const DROP_EDGE_Y: Pixels = px(320.0);
}

/// The loading and start screens.
pub mod screen {
    use super::{Pixels, px};

    /// The loading screen's column (`min(520px, 100%)`).
    pub const LOADING_WIDTH: Pixels = px(520.0);
    /// The loading title (`fontSize: 22`).
    pub const LOADING_TITLE: Pixels = px(22.0);
    /// The loading progress bar (`height: 6`).
    pub const LOADING_PROGRESS: Pixels = px(6.0);
    /// The share the loading screen shows as loaded (`34%`).
    pub const LOADING_PERCENT: f32 = 34.0;
    /// The start screen's top padding (`56px 24px`).
    pub const START_PADDING_Y: Pixels = px(56.0);
    /// The start screen's column (`maxWidth: 760`).
    pub const START_WIDTH: Pixels = px(760.0);
    /// The start screen heading (`fontSize: 28`).
    pub const HEADING: Pixels = px(28.0);
    /// The start screen's subtitle, card titles and repository names (`fontSize: 13.5`).
    pub const LEAD: Pixels = px(13.5);
    /// A start card's icon (`size={22}`).
    pub const CARD_ICON: Pixels = px(22.0);
    /// A start card's minimum width (`minmax(200px, 1fr)`).
    pub const CARD_MIN: Pixels = px(200.0);
    /// The search box (`height: 36`).
    pub const SEARCH_HEIGHT: Pixels = px(36.0);
    /// The repository row's star icon (`size={18}`).
    pub const ROW_ICON: Pixels = px(18.0);
    /// The "when" column (`width: 90`).
    pub const WHEN_WIDTH: Pixels = px(90.0);
    /// The opacity of a missing repository's row.
    pub const MISSING_OPACITY: f32 = 0.5;
}
