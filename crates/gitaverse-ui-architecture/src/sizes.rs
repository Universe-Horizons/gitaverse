//! Sizes the theme's metrics do not define, each named after where ui-spec.md (sections 2 to
//! 7 and 15) puts it. The geometry of the diagrams themselves (card sizes, gaps, margins) is
//! the view model's (`gitaverse_ui_model::architecture::{CARD_W, LANE_GAP, ..}`) and is not
//! repeated here; the type scale, spacing, radii and icon sizes are
//! `gitaverse_ui_theme::metrics`.

use gitaverse_ui_model::architecture::{LANE_HEAD, Lod};
use gitaverse_ui_theme::metrics::font;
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

/// A border of `width` at the zoom `zoom`: the zoom's width above 100 %, never thinner below
/// it. GPUI snaps a border to device pixels, so a zoomed 1 px border would be one device pixel
/// at the fitted zoom and a status or selection border would thin out the same way; a card's
/// border keeps its width at every zoom up to 100 % (1 px plain or removed, 1.5 px new or
/// changed, 2 px selected).
pub(crate) fn border_at(width: Pixels, zoom: f64) -> Pixels {
    px(f32::from(width) * f32_of(zoom.max(1.0)))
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
/// The least room between the canvas's hint and the corner controls beside it.
pub(crate) const HINT_GAP: Pixels = px(8.0);
/// The least height of a card's name row, times its font: one line of the name.
pub(crate) const NAME_LINE: f32 = 1.2;
/// A card's border (section 5.1: 1 px `line2`).
pub(crate) const BORDER: Pixels = px(1.0);
/// A new or changed card's border (section 15.3: 1.5 px in `add` or `warn`; a removed part's is
/// [`BORDER`] in `del`).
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
/// The least scale of a card's badge with its word (the Full and Names levels of detail): a
/// card's badge is drawn at the larger of the zoom and this, so its word stays readable (8 px
/// and more) at the zooms the app chooses, and a status is never colour alone.
pub(crate) const BADGE_MIN_SCALE: f64 = 0.85;
/// The least scale of a card's badge at the Marks level of detail, where it is its icon alone.
pub(crate) const BADGE_MARK_MIN_SCALE: f64 = 0.60;
/// The icon in a status badge.
pub(crate) const BADGE_ICON: Pixels = px(10.0);
/// The stripes of a removed card's hatch: their width and spacing (section 15.3).
pub(crate) const HATCH_WIDTH: f32 = 1.3;
/// The spacing of the hatch's stripes.
pub(crate) const HATCH_INTERVAL: f32 = 7.0;
/// The blur of a fairly new part's glow: a drop shadow with no offset (section 15.4: 14 px).
pub(crate) const GLOW_BLUR: Pixels = px(14.0);
/// Under this opacity a card has no glow (the mock hides it under 0.6): GPUI applies an
/// element's opacity to each of its layers by itself, so a glow under a stepped-back card
/// would show through its fill.
pub(crate) const GLOW_MIN_OPACITY: f32 = 0.6;
/// The age dot before a card's age (section 15.4: 6 px in `add`).
pub(crate) const AGE_DOT: Pixels = px(6.0);
/// The gap between the age dot and the age's text (the mock's 7 px from the text's start).
pub(crate) const AGE_GAP: Pixels = px(4.0);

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
/// The least zoom an inferred card's dashes are scaled by: [`DASH`] times the larger of the
/// zoom and this, so that at a small zoom the outline still reads as dashes, not dots.
pub(crate) const DASH_MIN_ZOOM: f64 = 0.75;
/// The thinnest a link is drawn at a small zoom, so that it never vanishes.
pub(crate) const MIN_LINK_WIDTH: f32 = 0.75;
/// The box a link's label is centred in at 100 % (GPUI cannot translate an element by half its
/// size): wider than the widest label, and grown with the label below 86 %. The pill's height,
/// font and where it stands are the view model's (`LABEL_H`, `LABEL_FONT`, `label_point`).
pub(crate) const LABEL_BOX: Pixels = px(240.0);
/// The small round status mark of a new, changed or removed link (section 5.2; the mock's
/// circle of radius 5.5). Where it stands is the view model's (`link_marks`, kept apart by
/// `MARK_ROOM`).
pub(crate) const LINK_MARK: f32 = 11.0;
/// The icon in a link's status mark (the mock's 9 px glyph).
pub(crate) const LINK_MARK_ICON: f32 = 9.0;
/// The least zoom a link's status mark is scaled by: 8 px across at the smallest zooms, so its
/// sign stays readable.
pub(crate) const LINK_MARK_MIN_ZOOM: f64 = 0.75;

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
/// How far around the corner controls a fitted picture keeps its cards: a card closer than this
/// to them makes the fit give way (it fits the picture above them).
pub(crate) const CORNER_CLEAR: f32 = 6.0;

// ------------------------------------------------------------------ headings and dots

/// The least font size of a lane's heading and of a layer's label at the zooms the app chooses
/// by itself (50 % and up), so that they read; under that only the room above the first card
/// makes them smaller ([`heading_font`]).
pub(crate) const HEADING_MIN_FONT: f32 = 9.0;
/// A heading's line height, as a factor of its font size (set explicitly, so that the room it
/// takes is known).
pub(crate) const HEADING_LINE: f32 = 1.2;
/// The least gap between a heading's line and a first-row card's status badge.
pub(crate) const HEADING_BADGE_GAP: f32 = 2.0;
/// What a lane's heading leaves of the gap beside its lane, at 100 %: its box is the lane's
/// width plus `LANE_GAP` less this, so that it may run into the gap without touching the next
/// lane's heading.
pub(crate) const HEADING_GAP_SPARE: f64 = 8.0;
/// The least scale of a dot along a link (ui-spec.md section 15.8): its radius times the larger
/// of the zoom and this, so that at a small zoom it stays larger than the background's stars.
pub(crate) const DOT_MIN_SCALE: f32 = 0.75;

/// The font size of a lane's heading or a layer's label at the zoom `zoom` and the level of
/// detail `lod`, its line `top_pad` under its lane's or band's top: the larger of
/// `font::CAPTION` times the zoom and the smaller of [`HEADING_MIN_FONT`] and what the room above
/// the first card allows.
///
/// That room is what a first-row card's status badge leaves: the first card stands `LANE_HEAD`
/// times the zoom under the lane's top, its badge rises `BADGE_HEIGHT` times its scale less half
/// the zoomed badge above it (the scale: the larger of the zoom and [`BADGE_MIN_SCALE`], or
/// [`BADGE_MARK_MIN_SCALE`] at the Marks level), and the heading's line, [`HEADING_LINE`] times
/// its font, ends [`HEADING_BADGE_GAP`] above the badge. So it is 9 px at every zoom from 50 %
/// and shrinks below that (7 px at 40 %).
pub(crate) fn heading_font(zoom: f64, lod: Lod, top_pad: Pixels) -> Pixels {
    let z = f32_of(zoom);
    let least = if lod == Lod::Marks {
        BADGE_MARK_MIN_SCALE
    } else {
        BADGE_MIN_SCALE
    };
    let scale = f32_of(zoom.max(least));
    let badge = f32::from(BADGE_HEIGHT);
    let rise = badge * scale - badge * z / 2.0;
    let room = f32_of(LANE_HEAD) * z - f32::from(top_pad) - rise - HEADING_BADGE_GAP;
    let fits = (room / HEADING_LINE).max(0.0);
    px((f32::from(font::CAPTION) * z).max(HEADING_MIN_FONT.min(fits)))
}

// ------------------------------------------------------------------ panels

/// An outline section row.
pub(crate) const OUTLINE_SECTION: Pixels = px(28.0);
/// An outline item row.
pub(crate) const OUTLINE_ROW: Pixels = px(26.0);
/// The indent of an outline item under its section.
pub(crate) const OUTLINE_INDENT: Pixels = px(18.0);
/// The narrowest an outline row cuts a part's name to (with an ellipsis), after its second
/// text and its age's text gave way; a shorter name keeps its own width.
pub(crate) const OUTLINE_NAME_MIN: Pixels = px(48.0);
/// An outline row's badge has its word, and a guess is marked beside it, from this width of the
/// outline on.
pub(crate) const OUTLINE_WORDS_FROM: Pixels = px(230.0);
/// How much faster than the name an outline row's age text shrinks (a flex shrink factor): the
/// age's text is cut before the name is, its dot stays.
pub(crate) const OUTLINE_AGE_SHRINK: f32 = 1000.0;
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
/// The small progress bar beside the Since button while the baseline is read (section 8).
pub(crate) const SINCE_PROGRESS: Pixels = px(48.0);
/// The Since menu's width: "Last commit" and its hint "uncommitted changes only" both whole.
pub(crate) const SINCE_MENU_WIDTH: Pixels = px(340.0);
/// The width of the pane head's controls (Since, Refresh, the Save dot, Save and Export): room
/// for "Since: 50 commits ago · 999 changes" beside the others, so the head has as many rows
/// for every Since label and the frame keeps its size when Since changes. The Since button
/// takes what the others leave and cuts its choice, never its count.
pub(crate) const HEAD_CONTROLS: Pixels = px(430.0);
/// The least height of the legend's Status group: its row of entries with Show removed, or the
/// sentence that says why it has none, so the legend is as high with a baseline as without.
pub(crate) const LEGEND_STATUS_ROW: Pixels = px(28.0);
/// The square in its status colour on an outline status chip (section 6).
pub(crate) const STATUS_SQUARE: Pixels = px(8.0);
/// A glow swatch of the legend's "Fairly new" group (the mock's `.glowsw`: 14 px).
pub(crate) const GLOW_SWATCH: Pixels = px(14.0);
/// The blur of a glow swatch (the mock's `box-shadow: 0 0 7px`).
pub(crate) const GLOW_SWATCH_BLUR: Pixels = px(7.0);

// ------------------------------------------------------------------ the sequence of a flow (10)

/// A participant's head: a part's card without its path line, in a column of
/// `SEQUENCE_COLUMN_W` (the view model's), with room on each side.
pub(crate) const PARTICIPANT_W: f32 = 176.0;
/// A participant's head's height: the name row and the kind line with the card's chrome.
pub(crate) const PARTICIPANT_H: f32 = 48.0;
/// A lifeline's width (section 10: 2 px in the kind's colour).
pub(crate) const LIFELINE_W: f32 = 2.0;
/// A lifeline's strength (section 10: the kind's colour at 40 %).
pub(crate) const LIFELINE_ALPHA: f32 = 0.4;
/// How far a failure or retry block's frame reaches beyond the lifelines of its messages.
pub(crate) const BLOCK_PAD: f32 = 36.0;
/// How far a message to its own sender loops out to the right of its lifeline.
pub(crate) const SELF_LOOP_W: f32 = 28.0;
/// How far apart the two legs of such a loop are.
pub(crate) const SELF_LOOP_H: f32 = 12.0;
/// How far below a message's line its button reaches (its text stands above the line).
pub(crate) const MESSAGE_BELOW: f32 = 6.0;
/// The width of a status card of the Flows tab (the analysis boards' cards: 460 px).
pub(crate) const FLOWS_CARD: Pixels = px(460.0);
