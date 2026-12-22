//! The sizes the graph's TSX and `app.css` rules set that the theme's shared metrics
//! (`gitaverse_ui_theme::metrics`) do not have, named after their CSS rule or TS element
//! (rust-coding-standards.md §15.3: no magic numbers). Sizes the theme has (`PILL_HEIGHT`, the
//! icon sizes, spacing, radii) come from the theme.

use gpui::{Pixels, px};

/// The header (`.pane-head` of `Universe.tsx`).
pub mod header {
    use super::{Pixels, px};

    /// The search box's flex basis (`.search-box { flex: 1 1 160px }`).
    pub const SEARCH_BASIS: Pixels = px(160.0);
    /// The narrowest search box: CSS never shrinks a box below its padding and border
    /// (`padding: 0 8px`, `border: 1px`), which taffy allows.
    pub const SEARCH_MIN_WIDTH: Pixels = px(18.0);
    /// The zoom reset button (`minWidth: 44`).
    pub const ZOOM_RESET_MIN_WIDTH: Pixels = px(44.0);

    // What the header shows by its own width (Rust addition). The search box gives way first
    // within each step, so a longer count or branch name does not cut anything off.

    /// The hint about the wheel shows from this width on.
    pub const HINT_FROM: Pixels = px(1380.0);
    /// The loaded count and the words "Size by" show from this width on.
    pub const COUNT_FROM: Pixels = px(980.0);
    /// The search says all it looks for from this width on, "Search" below it.
    pub const SEARCH_HINT_FROM: Pixels = px(870.0);
    /// "Focus HEAD" and "Load older" are words from this width on, icons below it.
    pub const WORDS_FROM: Pixels = px(700.0);
    /// The title and the names of the star sizes show from this width on.
    pub const SIZES_FROM: Pixels = px(480.0);
}

/// The canvas elements (`Universe.tsx`).
pub mod canvas {
    use super::{Pixels, px};

    /// The lane names take at most this share of the graph's own width (Rust addition).
    pub const LANE_COLUMN_SHARE: f32 = 0.42;
    /// Month tick labels sit this far below the canvas top (`.tick-label { top: 10px }`).
    pub const TICK_TOP: Pixels = px(10.0);
    /// The "Load older" strip at the history's left edge (`.load-older { width: 22px }`).
    pub const LOAD_OLDER_WIDTH: Pixels = px(22.0);
    /// Its chevron (`fontSize: 18`).
    pub const LOAD_OLDER_ICON: Pixels = px(18.0);
    /// A stash marker's target: the diamond, corner to corner.
    pub const STASH_NODE: Pixels = px(16.0);
    /// The working-changes node (`.wip-node { width: 26px; height: 26px }`).
    pub const WIP_NODE: Pixels = px(26.0);
    /// Its icon (`size={14}`).
    pub const WIP_ICON: Pixels = px(14.0);
    /// Its selection ring: the accent band (`0 0 0 5px`) over the background band (`3px`).
    pub const WIP_RING_OUTER: Pixels = px(5.0);
    /// The background band between the node and the accent ring.
    pub const WIP_RING_INNER: Pixels = px(3.0);
    /// The label beside the node: offset right of its centre, past its selection ring.
    pub const WIP_LABEL_X: Pixels = px(24.0);
    /// The label's first line.
    pub const WIP_TITLE_LINE: Pixels = px(16.0);
    /// Its second line.
    pub const WIP_SUB_LINE: Pixels = px(14.0);
}

/// Ref pills above a star (`.ref-pills`, `.ref-pill`).
pub mod pill {
    use super::{Pixels, px};

    /// Pill height (`.ref-pill { height: 15px }`).
    pub const HEIGHT: Pixels = px(15.0);
    /// Horizontal padding (`padding: 0 5px`).
    pub const PADDING_X: Pixels = px(5.0);
    /// Between pills, and between a pill's icon and text (`gap: 3px`).
    pub const GAP: Pixels = px(3.0);
    /// The pill icon (`size={11}`).
    pub const ICON: Pixels = px(11.0);
    /// The pull request pill's icon (`size={12}`).
    pub const PR_ICON: Pixels = px(12.0);
    /// Its review-state dot (`width: 6, height: 6`).
    pub const PR_DOT: Pixels = px(6.0);
    /// The conflict pill's icon (`size={13}`).
    pub const CONFLICT_ICON: Pixels = px(13.0);
    /// The chip of a merge with folded work (Rust addition): as high as fits under a star.
    pub const CHIP_HEIGHT: Pixels = px(16.0);
    /// Its horizontal padding.
    pub const CHIP_PADDING_X: Pixels = px(6.0);
    /// Its merge icon.
    pub const CHIP_ICON: Pixels = px(12.0);
}

/// The lane column (`.lane-row`, the drag preview).
pub mod lane {
    use super::{Pixels, px};

    /// The coloured bar at a lane row's left (`.lane-bar { width: 3px; border-radius: 0 3px
    /// 3px 0 }`).
    pub const BAR_WIDTH: Pixels = px(3.0);
    /// The bar's corner radius.
    pub const BAR_RADIUS: Pixels = px(3.0);
    /// The drag preview's height.
    pub const PREVIEW_HEIGHT: Pixels = px(24.0);
    /// The colour bar inside the drag preview.
    pub const PREVIEW_BAR_HEIGHT: Pixels = px(14.0);
    /// The first line of a row: the name with its icon or the HEAD pill.
    pub const NAME_LINE: Pixels = px(17.0);
    /// The second line: ahead and behind, a note, the pull request.
    pub const META_LINE: Pixels = px(15.0);
    /// The kind icon before a lane's name (Rust addition).
    pub const KIND_ICON: Pixels = px(12.0);
}

/// The floating tooltip card (`.tooltip`).
pub mod tip {
    use super::{Pixels, px};

    /// The message line (`fontSize: 12.5` in the tooltip JSX).
    pub const MESSAGE_FONT: Pixels = px(12.5);
    /// The author's avatar (`size={16}`).
    pub const AVATAR: Pixels = px(16.0);
    /// Its initials (`fontSize: 7.5`).
    pub const AVATAR_FONT: Pixels = px(7.5);
    /// The churn bar of the tooltip (`height: 4`).
    pub const BAR_HEIGHT: Pixels = px(4.0);
    /// The card slides up this far while it fades in (`gaFadeIn`: `translateY(2px)`).
    pub const FADE_SHIFT: f32 = 2.0;
}

/// The month axis and the stash diamond, painted on the canvas.
pub mod paint {
    use super::{Pixels, px};

    /// The axis band's bottom border and the month tick lines (`1px`).
    pub const HAIRLINE: Pixels = px(1.0);
    /// Half the stash diamond's side: turned 45° it is as high as a ref pill.
    pub const STASH_HALF: f64 = 5.0;
    /// The diamond's dashed outline (`stroke-width 1.5`, `stroke-dasharray 3 2`).
    pub const STASH_STROKE: Pixels = px(1.5);
    /// Dash and gap of that outline.
    pub const STASH_DASH: (Pixels, Pixels) = (px(3.0), px(2.0));
}
