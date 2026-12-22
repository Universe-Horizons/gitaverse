//! The sizes of `apps/desktop/src/styles/app.css`: the typography scale, radii, spacing, the
//! window frame, layout clamps, control and row heights, and the metrics of the shared
//! surfaces (menus, tooltips, toasts, dialogs, the palette, scrollbars and the focus ring).
//!
//! Every value is the stylesheet's, in pixels; each constant names the CSS class it comes from.
//! Views take sizes from here instead of writing pixel numbers (rust-coding-standards.md
//! §15.3). What `app.css` expressed with `vw`/`vh` and `clamp()` is a [`Clamp`] resolved
//! against the window size.
//!
//! GPUI has no letter spacing and no `text-transform`; the eyebrow and section titles are
//! upper-cased by the widgets that show them ([`crate::widgets::eyebrow`]).

use gpui::{FontWeight, Pixels, px};

/// `clamp(min, fraction × viewport, max)`: a size that follows the window between two bounds
/// (the column widths of `.workspace` and `.lane-col`, the palette width).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clamp {
    /// Lower bound.
    pub min: Pixels,
    /// Fraction of the viewport (`19vw` is `0.19`).
    pub fraction: f32,
    /// Upper bound.
    pub max: Pixels,
}

impl Clamp {
    /// The size for a viewport of `viewport` pixels (width for `vw`, height for `vh`).
    pub fn resolve(self, viewport: Pixels) -> Pixels {
        (viewport * self.fraction).clamp(self.min, self.max)
    }
}

/// The typography scale: every font size of `app.css`, smallest first.
pub mod font {
    use super::{FontWeight, Pixels, px};

    /// 8.5 px: commit star labels (`.star`).
    pub const MICRO: Pixels = px(8.5);
    /// 9.5 px: head and ref pills (`.head-pill`, `.ref-pill`).
    pub const PILL: Pixels = px(9.5);
    /// 10 px: status badges (`.badge`).
    pub const BADGE: Pixels = px(10.0);
    /// 10.5 px: key hints, counts, lane meta, palette sections (`.kbd`, `.tb-count`,
    /// `.lane-meta`, `.palette-sec`, `.star-stat`).
    pub const CAPTION: Pixels = px(10.5);
    /// 11 px: eyebrows, section titles, menu titles, ticks, SHA buttons (`.eyebrow`,
    /// `.sec-title`, `.menu-title`, `.tick-label`, `.sha-btn`, `.tab-key`, `.axis-head`).
    pub const LABEL: Pixels = px(11.0);
    /// 11.5 px: small buttons, segments, the status bar, menu subtitles (`.btn.sm`, `.seg-btn`,
    /// `.statusbar`, `.link-btn`, `.menu-rich .sub`, `.ir-select`).
    pub const SMALL: Pixels = px(11.5);
    /// 12 px: buttons, code, chips, notices (`.btn`, `.code`, `.chip-btn`, `.notice`,
    /// `.profile-btn`, `.toast-undo`, `.merge-pane-head`, `.commit-push`).
    pub const CODE: Pixels = px(12.0);
    /// 12.5 px: tabs, toolbar buttons, menu items, inputs, file names (`.tab`, `.tb-btn`,
    /// `.menu-item`, `.field`, `.bare-input`, `.file-name`, `.btn.md`, `.palette-trigger`).
    pub const UI: Pixels = px(12.5);
    /// 13 px: the body (`html, body`), dialog text, the commit button, empty states.
    pub const BODY: Pixels = px(13.0);
    /// 16 px: commit and dialog titles (`.commit-title`, `.modal-title`).
    pub const TITLE: Pixels = px(16.0);

    /// `font-weight: 500` (key hints, menu titles, mono labels).
    pub const MEDIUM: FontWeight = FontWeight::MEDIUM;
    /// `font-weight: 600` (primary buttons, badges, titles).
    pub const SEMIBOLD: FontWeight = FontWeight::SEMIBOLD;
    /// `font-weight: 700` (the brand mark, star labels).
    pub const BOLD: FontWeight = FontWeight::BOLD;
}

/// Line heights.
pub mod line_height {
    use super::{Pixels, px};

    /// `.code`, `.merge-code`: 20 px per diff line.
    pub const CODE: Pixels = px(20.0);
    /// `.badge`: 18 px.
    pub const BADGE: Pixels = px(18.0);
    /// `.star-stat`: 13 px.
    pub const STAR_STAT: Pixels = px(13.0);
    /// `.modal-text`, `.hook-log`: 1.55.
    pub const PROSE: f32 = 1.55;
    /// Toast messages: 1.45.
    pub const TOAST: f32 = 1.45;
    /// `.commit-title`: 1.35.
    pub const TITLE: f32 = 1.35;
}

/// Corner radii, smallest first.
pub mod radius {
    use super::{Pixels, px};

    /// 2 px: the churn bar, stash diamonds, progress bars.
    pub const HAIRLINE: Pixels = px(2.0);
    /// 3 px: word highlights (`.seg-run`).
    pub const RUN: Pixels = px(3.0);
    /// 4 px: icon buttons, badges, pills (`.icon-btn`, `.badge`, `.head-pill`, `.ref-pill`).
    pub const XS: Pixels = px(4.0);
    /// 5 px: small buttons, key hints, segments (`.btn.sm`, `.kbd`, `.seg-btn`, `.sha-btn`).
    pub const SM: Pixels = px(5.0);
    /// 6 px: menu items, tree and file rows (`.menu-item`, `.tree-row`, `.file-row`).
    pub const ROW: Pixels = px(6.0);
    /// 7 px: buttons and controls (`.btn`, `.seg`, `.tb-btn`, `.filter-box`, `.search-box`).
    pub const CONTROL: Pixels = px(7.0);
    /// 8 px: fields, medium buttons, notices (`.field`, `.btn.md`, `.notice`, `.commit-main`).
    pub const FIELD: Pixels = px(8.0);
    /// 9 px: message boxes, choices, repository rows (`.message-box`, `.choice`, `.repo-row`).
    pub const BOX: Pixels = px(9.0);
    /// 10 px: menus, toasts, cards, the floating bar (`.menu`, `.toast`, `.card`).
    pub const MENU: Pixels = px(10.0);
    /// 11 px: the conflict pill.
    pub const PILL: Pixels = px(11.0);
    /// 12 px: start cards and the graph tooltip (`.start-card`, `.tooltip`).
    pub const CARD: Pixels = px(12.0);
    /// 14 px: dialogs and the palette (`.modal`, `.palette`), and the profile button.
    pub const DIALOG: Pixels = px(14.0);
}

/// The spacing scale: the gaps and paddings `app.css` uses.
pub mod space {
    use super::{Pixels, px};

    /// 1 px.
    pub const PX1: Pixels = px(1.0);
    /// 2 px.
    pub const PX2: Pixels = px(2.0);
    /// 3 px.
    pub const PX3: Pixels = px(3.0);
    /// 4 px.
    pub const PX4: Pixels = px(4.0);
    /// 5 px.
    pub const PX5: Pixels = px(5.0);
    /// 6 px.
    pub const PX6: Pixels = px(6.0);
    /// 7 px.
    pub const PX7: Pixels = px(7.0);
    /// 8 px.
    pub const PX8: Pixels = px(8.0);
    /// 9 px.
    pub const PX9: Pixels = px(9.0);
    /// 10 px.
    pub const PX10: Pixels = px(10.0);
    /// 12 px.
    pub const PX12: Pixels = px(12.0);
    /// 14 px.
    pub const PX14: Pixels = px(14.0);
    /// 16 px.
    pub const PX16: Pixels = px(16.0);
    /// 20 px.
    pub const PX20: Pixels = px(20.0);
    /// 24 px.
    pub const PX24: Pixels = px(24.0);
}

/// Icon sizes (the `size` of TS `<Icon>` and the `font-size` of icon classes).
pub mod icon {
    use super::{Pixels, px};

    /// The default (`Icon` `size = 16`), also `.split-caret` and `.zoom-btn`.
    pub const DEFAULT: Pixels = px(16.0);
    /// `.icon-btn`: 15 px.
    pub const BUTTON: Pixels = px(15.0);
    /// `.tb-btn .ms`: 18 px.
    pub const TOOLBAR: Pixels = px(18.0);
    /// Toast icons: 17 px.
    pub const TOAST: Pixels = px(17.0);
    /// Dialog and banner icons: 20 px.
    pub const DIALOG: Pixels = px(20.0);
    /// Small inline icons: 14 px.
    pub const SMALL: Pixels = px(14.0);
}

/// The window frame (`.app` grid rows) and the panels.
pub mod frame {
    use super::{Pixels, px};

    /// The title bar row: 38 px (also the top of `.cover`).
    pub const TITLEBAR: Pixels = px(38.0);
    /// The toolbar row: 46 px.
    pub const TOOLBAR: Pixels = px(46.0);
    /// The status bar row: 26 px.
    pub const STATUSBAR: Pixels = px(26.0);
    /// `.pane-head`: 40 px.
    pub const PANE_HEAD: Pixels = px(40.0);
    /// `.axis-head`: 34 px.
    pub const AXIS_HEAD: Pixels = px(34.0);
    /// `.tb-sep`: 20 px high.
    pub const TOOLBAR_SEPARATOR: Pixels = px(20.0);
    /// The blur of translucent bars (`backdrop-filter: blur(16px)`; GPUI has no backdrop
    /// blur, so bars paint `--panel` over the starfield).
    pub const BAR_BLUR: Pixels = px(16.0);
}

/// Layout clamps and breakpoints.
pub mod layout {
    use super::{Clamp, Pixels, px};

    /// The left panel column: `clamp(180px, 19vw, 256px)` (`App.tsx`).
    pub const LEFT_PANEL: Clamp = Clamp {
        min: px(180.0),
        fraction: 0.19,
        max: px(256.0),
    };
    /// The right panel column: `clamp(270px, 27vw, 352px)` (`App.tsx`).
    pub const RIGHT_PANEL: Clamp = Clamp {
        min: px(270.0),
        fraction: 0.27,
        max: px(352.0),
    };
    /// The lane name column of the graph: `clamp(150px, 17vw, 232px)` (`.lane-col`).
    pub const LANE_COLUMN: Clamp = Clamp {
        min: px(150.0),
        fraction: 0.17,
        max: px(232.0),
    };
    /// Labels marked `.nh` hide at or below this window width (`@media (max-width: 1240px)`).
    pub const NARROW_WINDOW: Pixels = px(1240.0);
    /// Every button of the toolbar has its words from this window width on (Rust addition): the
    /// buttons of the panels take room in a window just wider than [`NARROW_WINDOW`], so Undo,
    /// Redo and Terminal, which their icons say well enough, are icons there.
    pub const ALL_WORDS_FROM: Pixels = px(1340.0);
    /// The left panel starts collapsed below this window width (`App.tsx`).
    pub const COLLAPSE_LEFT_BELOW: Pixels = px(1100.0);
    /// The graph area takes at most this share of the main column (`.graph-area`), as long as
    /// nobody chose a height for the bottom pane.
    pub const GRAPH_MAX_HEIGHT: f32 = 0.62;
    /// The narrowest and the widest the left panel can be made (Rust addition).
    pub const LEFT_PANEL_LIMITS: (Pixels, Pixels) = (px(160.0), px(480.0));
    /// The narrowest and the widest the right panel can be made (Rust addition).
    pub const RIGHT_PANEL_LIMITS: (Pixels, Pixels) = (px(240.0), px(640.0));
    /// The lowest the bottom pane can be made (Rust addition).
    pub const BOTTOM_PANE_MIN: Pixels = px(120.0);
    /// The panels leave the graph at least this width (Rust addition).
    pub const GRAPH_MIN_WIDTH: Pixels = px(360.0);
    /// The area of a divider that reacts to the pointer, over the line (Rust addition).
    pub const DIVIDER_GRIP: Pixels = px(9.0);
    /// How much of the right panel's grip lies over the graph: it leaves the thumb of the
    /// graph's scrollbar free ([`scrollbar::THUMB_INSET`](super::scrollbar::THUMB_INSET)).
    pub const DIVIDER_OVER_SCROLLBAR: Pixels = px(2.0);
    /// A divider's line while it is pointed at, dragged or focused (Rust addition).
    pub const DIVIDER_ACTIVE: Pixels = px(2.0);
    /// How far an arrow key moves a divider, and with Shift (Rust addition).
    pub const DIVIDER_STEP: Pixels = px(16.0);
    /// See [`DIVIDER_STEP`].
    pub const DIVIDER_BIG_STEP: Pixels = px(64.0);
}

/// Controls: buttons, segments, inputs, chips.
pub mod control {
    use super::{Pixels, px};

    /// `.btn`: 28 px high, 10 px side padding, 5 px gap.
    pub const BUTTON_HEIGHT: Pixels = px(28.0);
    /// `.btn` side padding.
    pub const BUTTON_PADDING: Pixels = px(10.0);
    /// `.btn` icon gap.
    pub const BUTTON_GAP: Pixels = px(5.0);
    /// `.btn.sm`: 22 px high.
    pub const BUTTON_SM_HEIGHT: Pixels = px(22.0);
    /// `.btn.sm` side padding.
    pub const BUTTON_SM_PADDING: Pixels = px(8.0);
    /// A link-style button's side padding (Rust addition), cancelled by a negative margin so its
    /// text lines up with the text around it while the focus ring and hover keep off the letters.
    pub const LINK_PADDING: Pixels = px(4.0);
    /// `.btn.md`: 32 px high.
    pub const BUTTON_MD_HEIGHT: Pixels = px(32.0);
    /// `.btn.md` side padding.
    pub const BUTTON_MD_PADDING: Pixels = px(14.0);
    /// `.icon-btn` padding.
    pub const ICON_BUTTON_PADDING: Pixels = px(2.0);
    /// `.tb-btn`: 30 px high, 9 px side padding, 6 px gap.
    pub const TOOLBAR_BUTTON_HEIGHT: Pixels = px(30.0);
    /// `.tb-btn` side padding.
    pub const TOOLBAR_BUTTON_PADDING: Pixels = px(9.0);
    /// `.split-caret`: 20 px wide.
    pub const SPLIT_CARET_WIDTH: Pixels = px(20.0);
    /// `.seg` padding and gap.
    pub const SEG_PADDING: Pixels = px(2.0);
    /// `.seg-btn`: 22 px high, 8 px side padding.
    pub const SEG_BUTTON_HEIGHT: Pixels = px(22.0);
    /// `.seg-btn` side padding.
    pub const SEG_BUTTON_PADDING: Pixels = px(8.0);
    /// A `.seg-btn` that shows an icon in place of its word (Rust addition).
    pub const SEG_ICON_PADDING: Pixels = px(4.0);
    /// `.zoom-btn`: 22 px square.
    pub const ZOOM_BUTTON: Pixels = px(22.0);
    /// `.field`: 34 px high, 10 px side padding.
    pub const FIELD_HEIGHT: Pixels = px(34.0);
    /// `.field` side padding.
    pub const FIELD_PADDING: Pixels = px(10.0);
    /// `.filter-box`, `.palette-trigger`: 30 px high.
    pub const FILTER_HEIGHT: Pixels = px(30.0);
    /// `.search-box`, `.chip-btn`: 28 px high.
    pub const SEARCH_HEIGHT: Pixels = px(28.0);
    /// `.search-box` maximum width.
    pub const SEARCH_MAX_WIDTH: Pixels = px(280.0);
    /// `.kbd` padding: 3 px by 6 px.
    pub const KBD_PADDING_Y: Pixels = px(3.0);
    /// `.kbd` side padding.
    pub const KBD_PADDING_X: Pixels = px(6.0);
    /// `.badge`: 18 px wide.
    pub const BADGE_WIDTH: Pixels = px(18.0);
    /// `.sha-btn`, `.conflict-pill`, `.toast-undo`: 22 px high.
    pub const PILL_HEIGHT: Pixels = px(22.0);
    /// `.parent-btn`: 20 px high.
    pub const PARENT_BUTTON_HEIGHT: Pixels = px(20.0);
    /// `.commit-main`, `.commit-push`: 36 px high.
    pub const COMMIT_BUTTON_HEIGHT: Pixels = px(36.0);
    /// `.profile-btn`: 28 px high, 14 px radius.
    pub const PROFILE_HEIGHT: Pixels = px(28.0);
    /// `.ir-select`: 26 px high.
    pub const SELECT_HEIGHT: Pixels = px(26.0);
    /// Toast action buttons: 26 px high.
    pub const TOAST_ACTION_HEIGHT: Pixels = px(26.0);
    /// `.brand-mark`: 20 px square.
    pub const BRAND_MARK: Pixels = px(20.0);
    /// `.tab-dot`: 7 px.
    pub const TAB_DOT: Pixels = px(7.0);
    /// The default avatar (`Avatar` `size = 22`, `fontSize = 8`).
    pub const AVATAR: Pixels = px(22.0);
    /// The default avatar initials size.
    pub const AVATAR_FONT: Pixels = px(8.0);
    /// The ring around stacked avatars (`border: 2px solid var(--panel)`).
    pub const AVATAR_RING: Pixels = px(2.0);
}

/// Rows of lists and trees.
pub mod row {
    use super::{Pixels, px};

    /// `.menu-item`: 28 px.
    pub const MENU_ITEM: Pixels = px(28.0);
    /// `.tree-row`: 27 px.
    pub const TREE: Pixels = px(27.0);
    /// `.sec-head`: 26 px.
    pub const SECTION_HEAD: Pixels = px(26.0);
    /// `.file-row`: 28 px.
    pub const FILE: Pixels = px(28.0);
    /// `.group-head`, `.hunk-head`, `.merge-pane-head`: 30 px.
    pub const GROUP_HEAD: Pixels = px(30.0);
    /// `.palette-row`: 34 px.
    pub const PALETTE: Pixels = px(34.0);
    /// `.ir-row`: 40 px.
    pub const REBASE_ITEM: Pixels = px(40.0);
}

/// The diff and merge views.
pub mod diff {
    use super::{Pixels, px};

    /// `.ln`: 44 px line-number gutter with 8 px right padding.
    pub const LINE_NUMBER_WIDTH: Pixels = px(44.0);
    /// `.ln` right padding.
    pub const LINE_NUMBER_PADDING: Pixels = px(8.0);
    /// `.sign`: 22 px.
    pub const SIGN_WIDTH: Pixels = px(22.0);
    /// `.src` right padding.
    pub const SOURCE_PADDING: Pixels = px(24.0);
    /// `.dl.selected`: the 3 px accent bar.
    pub const SELECTED_BAR: Pixels = px(3.0);
}

/// Popover surfaces: menus, tooltips, toasts, dialogs and the palette.
pub mod overlay {
    use super::{Clamp, Pixels, px};

    /// `.menu` padding.
    pub const MENU_PADDING: Pixels = px(6.0);
    /// The context menu width (`Menus.tsx`: `width: 250`).
    pub const CONTEXT_MENU_WIDTH: Pixels = px(250.0);
    /// The context menu stays this far from the right edge (`window.innerWidth - 260`).
    pub const CONTEXT_MENU_EDGE_X: Pixels = px(260.0);
    /// The context menu stays this far from the bottom edge (`window.innerHeight - 420`).
    pub const CONTEXT_MENU_EDGE_Y: Pixels = px(420.0);
    /// `.menu-sep` side margin.
    pub const MENU_SEPARATOR_INSET: Pixels = px(6.0);
    /// `.tooltip` (the graph tooltip): 280 px wide.
    pub const TOOLTIP_WIDTH: Pixels = px(280.0);
    /// `.toasts`: 16 px from the right edge.
    pub const TOASTS_RIGHT: Pixels = px(16.0);
    /// `.toasts`: 38 px from the bottom edge (above the status bar).
    pub const TOASTS_BOTTOM: Pixels = px(38.0);
    /// `.toasts` width: `min(400px, 90vw)`.
    pub const TOASTS_WIDTH: Clamp = Clamp {
        min: px(0.0),
        fraction: 0.9,
        max: px(400.0),
    };
    /// The indent of a toast's fix hint and actions under its message (`paddingLeft: 26`).
    pub const TOAST_INDENT: Pixels = px(26.0);
    /// `.palette` width: `min(620px, 92vw)`.
    pub const PALETTE_WIDTH: Clamp = Clamp {
        min: px(0.0),
        fraction: 0.92,
        max: px(620.0),
    };
    /// `.palette` maximum height: 62vh.
    pub const PALETTE_MAX_HEIGHT: f32 = 0.62;
    /// `.palette-backdrop` top padding: 12vh.
    pub const PALETTE_TOP: f32 = 0.12;
    /// `.modal-backdrop` padding.
    pub const MODAL_MARGIN: Pixels = px(24.0);
    /// `.modal-body` padding.
    pub const MODAL_PADDING: Pixels = px(20.0);
    /// `.floating-bar` offsets from the bottom-right corner: 20 px right, 18 px bottom.
    pub const FLOATING_BAR_RIGHT: Pixels = px(20.0);
    /// `.floating-bar` bottom offset.
    pub const FLOATING_BAR_BOTTOM: Pixels = px(18.0);
}

/// `::-webkit-scrollbar`: 10 px wide, a 4 px thumb inset by 3 px, fully rounded.
pub mod scrollbar {
    use super::{Pixels, px};

    /// The scrollbar width.
    pub const WIDTH: Pixels = px(10.0);
    /// The transparent border around the thumb.
    pub const THUMB_INSET: Pixels = px(3.0);
}

/// The keyboard focus ring (`:focus-visible { outline: 2px solid var(--focus);
/// outline-offset: 1px }`).
pub mod focus {
    use super::{Pixels, px};

    /// The ring width.
    pub const RING: Pixels = px(2.0);
    /// The gap between the element and the ring.
    pub const OFFSET: Pixels = px(1.0);
}

#[cfg(test)]
mod tests;
