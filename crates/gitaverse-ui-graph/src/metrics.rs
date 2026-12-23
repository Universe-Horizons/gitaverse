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

/// The rows and what stands on them.
pub mod rows {
    use super::{Pixels, px};

    /// The line of titles over the rows, marks included.
    pub const TITLES: Pixels = px(26.0);
    /// The mark over a lane that comes from above the view.
    pub const MARK: Pixels = px(3.0);
    /// The area of a mark that takes clicks.
    pub const MARK_TARGET: Pixels = px(10.0);
    /// The bar at the left edge of the picked row.
    pub const PICKED_BAR: Pixels = px(2.0);
    /// The author's avatar.
    pub const AVATAR: Pixels = px(18.0);
    /// Its initials.
    pub const AVATAR_FONT: Pixels = px(7.5);
    /// A stash marker, corner to corner.
    pub const STASH_NODE: Pixels = px(16.0);
    /// The icon in the ring of the working changes, as a share of the ring.
    pub const WIP_ICON_SHARE: f32 = 0.55;
    /// The ring around the working changes when they are picked: the accent band over the
    /// background band.
    pub const WIP_RING_OUTER: Pixels = px(3.0);
    /// See [`WIP_RING_OUTER`].
    pub const WIP_RING_INNER: Pixels = px(1.5);
}

/// The pills at the right end of a commit's text.
pub mod pill {
    use super::{Pixels, px};

    /// Pill height: it fits the lowest row (24 px).
    pub const HEIGHT: Pixels = px(18.0);
    /// Horizontal padding.
    pub const PADDING_X: Pixels = px(6.0);
    /// Between pills, and between the parts of a pill.
    pub const GAP: Pixels = px(5.0);
    /// The icon.
    pub const ICON: Pixels = px(12.0);
    /// The HEAD mark's horizontal padding and height.
    pub const HEAD_PADDING_X: Pixels = px(5.0);
    /// See [`HEAD_PADDING_X`].
    pub const HEAD_HEIGHT: Pixels = px(14.0);
    /// The dot with the state of a pull request.
    pub const DOT: Pixels = px(6.0);
}

/// The pill that follows the pointer while a branch is dragged.
pub mod preview {
    use super::{Pixels, px};

    /// Its height.
    pub const HEIGHT: Pixels = px(24.0);
    /// The colour bar inside it.
    pub const BAR_WIDTH: Pixels = px(3.0);
    /// See [`BAR_WIDTH`].
    pub const BAR_HEIGHT: Pixels = px(14.0);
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

/// What is painted on the canvas: the stash diamond, the arrow towards a star out of view.
pub mod paint {
    use super::{Pixels, px};

    /// Width and height of the arrow.
    pub const ARROW: (f64, f64) = (6.0, 9.0);
    /// Half the stash diamond's side: turned 45° it is as high as a pill's icon.
    pub const STASH_HALF: f64 = 5.0;
    /// The diamond's dashed outline (`stroke-width 1.5`, `stroke-dasharray 3 2`).
    pub const STASH_STROKE: Pixels = px(1.5);
    /// Dash and gap of that outline.
    pub const STASH_DASH: (Pixels, Pixels) = (px(3.0), px(2.0));
}
