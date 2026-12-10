//! Sizes the theme's metrics do not define, each named after where ui-spec.md (sections 2 to
//! 7 and 15) puts it. The geometry of the diagrams themselves (card sizes, gaps, margins) is
//! the view model's (`gitaverse_ui_model::architecture::{CARD_W, LANE_GAP, ..}`) and is not
//! repeated here; the type scale, spacing, radii and icon sizes are
//! `gitaverse_ui_theme::metrics`.

use gpui::{Pixels, px};

// ------------------------------------------------------------------ zoom

/// `x` as an `f32`: a zoom, a share of 0..1 or a canvas coordinate, which an `f32` holds.
#[expect(
    clippy::cast_possible_truncation,
    reason = "zooms, shares and canvas coordinates stay far inside f32's range"
)]
pub(crate) fn f32_of(x: f64) -> f32 {
    x as f32
}

/// `size` at the zoom `zoom`. GPUI has no scale transform for elements, so a card drawn at a
/// zoom has every size and font size multiplied by it (ui-spec.md section 15.12); this is the
/// one place that multiplication happens.
pub(crate) fn zoomed(size: Pixels, zoom: f64) -> Pixels {
    px(f32::from(size) * f32_of(zoom))
}

/// A measure of the view model (pixels at 100 %, an `f64` such as `CARD_LINE`) at the zoom
/// `zoom`.
pub(crate) fn scaled(size: f64, zoom: f64) -> Pixels {
    px(f32_of(size * zoom))
}

// ------------------------------------------------------------------ a part's card (5.1)

/// The band along a card's left edge, in its kind's colour (section 5.1: 5 px).
pub(crate) const BAND: Pixels = px(5.0);
/// The icon chip of a card (section 5.1: 20 × 20).
pub(crate) const CHIP: Pixels = px(20.0);
/// The icon chip of an outline row and of a legend entry (section 6: 16 × 16).
pub(crate) const SMALL_CHIP: Pixels = px(16.0);
/// The icon on a small chip.
pub(crate) const SMALL_CHIP_ICON: Pixels = px(11.0);
/// A card's border (section 5.1: 1 px `line2`).
pub(crate) const BORDER: Pixels = px(1.0);
/// A card's border with a status (section 15.3: 1.5 px in `add`, `warn` or `del`).
pub(crate) const STATUS_BORDER: Pixels = px(1.5);
/// The selected card's border (section 5.1: 2 px `accent`).
pub(crate) const SELECTED_BORDER: Pixels = px(2.0);
/// The strength of a removed part's border and link (section 15.3: `del` at 75 %).
pub(crate) const REMOVED_ALPHA: f32 = 0.75;
/// The tint of a card's fill with its kind's colour in the dark theme (section 5.1: 9 %).
pub(crate) const TINT_DARK: f32 = 0.09;
/// The tint in the light theme (section 5.1: 7 %; none in high contrast).
pub(crate) const TINT_LIGHT: f32 = 0.07;
/// The tint of a layer's background in Components (section 15.2: the layer's colour at 7 %).
pub(crate) const LAYER_TINT: f32 = 0.07;
/// A status badge's height (section 15.3: 16 px).
pub(crate) const BADGE_HEIGHT: Pixels = px(16.0);
/// How far a card's badge sits from its right edge.
pub(crate) const BADGE_INSET: Pixels = px(10.0);
/// The icon in a status badge.
pub(crate) const BADGE_ICON: Pixels = px(10.0);
/// The stripes of a removed card's hatch: their width and spacing (section 15.3).
pub(crate) const HATCH_WIDTH: f32 = 1.3;
/// The spacing of the hatch's stripes.
pub(crate) const HATCH_INTERVAL: f32 = 7.0;

// ------------------------------------------------------------------ links (5.2)

/// A link at rest: `muted` at 75 % (section 15.2).
pub(crate) const LINK_ALPHA: f32 = 0.75;
/// A lit link: `text` at 92 % (section 15.2).
pub(crate) const LINK_LIT_ALPHA: f32 = 0.92;
/// A new or changed link's width (section 5.2: 2 px).
pub(crate) const STATUS_LINK_WIDTH: f32 = 2.0;
/// A removed link's width (section 5.2: 1 px).
pub(crate) const REMOVED_LINK_WIDTH: f32 = 1.0;
/// The dash and the gap of an approximate link (the mock's `stroke-dasharray: 4 3`).
pub(crate) const DASH: (f32, f32) = (4.0, 3.0);
/// The thinnest a link is drawn at a small zoom, so that it never vanishes.
pub(crate) const MIN_LINK_WIDTH: f32 = 0.75;
/// The box a link's label is centred in (GPUI cannot translate an element by half its size).
pub(crate) const LABEL_BOX: Pixels = px(240.0);
/// A link label's pill height.
pub(crate) const LABEL_HEIGHT: Pixels = px(18.0);

// ------------------------------------------------------------------ canvas mechanics

/// How much one notch of Ctrl+wheel zooms (a factor; the graph's wheel zoom feels the same).
pub(crate) const WHEEL_ZOOM: f64 = 1.1;
/// The pixels a wheel line scrolls when the platform gives lines, not pixels.
pub(crate) const WHEEL_LINE: Pixels = px(20.0);
/// A pointer drag pans once it moved this far (the graph's threshold).
pub(crate) const PAN_THRESHOLD: f32 = 4.0;
/// The zoom percentage between the zoom buttons.
pub(crate) const ZOOM_TEXT: Pixels = px(40.0);
/// The corner controls' distance from the canvas's bottom right corner.
pub(crate) const CORNER_INSET: Pixels = px(10.0);

// ------------------------------------------------------------------ panels

/// An outline section row.
pub(crate) const OUTLINE_SECTION: Pixels = px(28.0);
/// An outline item row.
pub(crate) const OUTLINE_ROW: Pixels = px(26.0);
/// The indent of an outline item under its section.
pub(crate) const OUTLINE_INDENT: Pixels = px(18.0);
/// A legend line sample's length (the mock's `.lgi .ln`).
pub(crate) const LINE_SAMPLE: Pixels = px(22.0);
/// A legend dot sample (section 15.8: a dot 4 px across).
pub(crate) const DOT_SAMPLE: Pixels = px(5.0);
/// The width of an attribute's label in Details (the mock's `.kv`).
pub(crate) const DETAILS_KEY: Pixels = px(88.0);
/// The gutter of an excerpt's line numbers (the mock's `.ex pre i`).
pub(crate) const EXCERPT_GUTTER: Pixels = px(34.0);
/// The width of the card of a whole-view state (first time, reading, failed).
pub(crate) const STATE_CARD: Pixels = px(480.0);
/// The progress bar of the reading card.
pub(crate) const STATE_PROGRESS: Pixels = px(320.0);
/// The narrowest an Overview card is before the cards wrap.
pub(crate) const OVERVIEW_CARD: Pixels = px(340.0);
/// The Of menu's width.
pub(crate) const MENU_WIDTH: Pixels = px(260.0);
/// The thin bar under the pane head.
pub(crate) const BAR_HEIGHT: Pixels = px(36.0);
/// The status dot of the Save button (section 3: a `FiberManualRecord` dot in `warn`).
pub(crate) const SAVE_DOT: Pixels = px(8.0);
