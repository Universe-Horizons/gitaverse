//! What one frame of the Universe shows: the pure half of `Universe.tsx`'s render.
//!
//! [`plan_frame`] turns the state, the [`GraphIndex`] and the visible part of the canvas into
//! a [`FramePlan`]: edges and their glow, the working-changes line, stash markers, stars with
//! their labels and pills, the selection halo, month ticks and the working-changes node, all in
//! content pixels (the canvas before scrolling).
//!
//! The lane nebulae of `Universe.tsx` (a blurred line along each lane) are not planned: their
//! SVG filter (`gaNeb`, `objectBoundingBox` units) has an empty region on a horizontal line, so
//! the prototype never drew them, in any theme, and the port matches what it showed. The view paints and lays out the
//! plan; tests check it without a window. Only what intersects the viewport (plus a margin for
//! labels) is planned, so the cost of a frame does not grow with the history.

use std::collections::BTreeMap;

use gitaverse_ui_model::demo::{DEMO_NOW, churn, lane as demo_lane, relative_date, short_sha};
use gitaverse_ui_model::fold::{chip_tails, commits_label, fold_a11y, fold_churn};
use gitaverse_ui_model::graph::{
    GraphGeometry, PathCommand, Point, STAR_GRADIENT, StarStopColor, churn_known, col_x, edge_path,
    geometry, is_merge, kfmt, matches_search, node_size, remote_markers,
};
use gitaverse_ui_model::{AppState, Commit, Fold, Selection, StageState};
use gitaverse_ui_theme::{IconName, Theme, css_color};
use gpui::Rgba;

use crate::index::GraphIndex;
use crate::row::{self, Mark, Row};

/// Content drawn past the visible edges, so labels and pills of stars just outside still show.
const CULL_MARGIN: f64 = row::PILLS_REACH;
/// And at least this many columns: a chip reaches over one, and the two commits next to it
/// decide where it ends.
const CULL_COLUMNS: f64 = 3.0;
/// An edge's glow reaches this far from its line.
const GLOW_REACH: f64 = 6.0;
/// The canvas extends this far past the working-changes node (TS `X(wipCol) + 220`).
const TRAILING_SPACE: f64 = 220.0;
/// Space under the last lane (TS `gh = … + 12`).
const BOTTOM_SPACE: f64 = 12.0;
/// Opacity of a star (and its label and pills) that is not in focus.
pub const DIM_OPACITY: f32 = 0.18;
/// Half the working-changes node (`.wip-node` is 26 px).
pub const WIP_RADIUS: f64 = 13.0;
/// Stars show their size label from this column width on (TS `g.cw >= 64`).
const LABEL_MIN_COLUMN: f64 = 64.0;
/// A merge's chip may take two columns, and at least this much when zoomed out.
const CHIP_MIN_WIDTH: f64 = 120.0;
/// The working-changes node with its selection ring reaches this far from its centre.
const WIP_REACH: f64 = 18.0;
/// The newest end keeps the working-changes node at least this far from the left edge of a
/// narrow view, so that the node is whole and its label has the rest.
const WIP_FROM_LEFT: f64 = 36.0;
/// A star takes clicks at least this wide, however small it is drawn.
const MIN_TARGET: f64 = 24.0;

/// The visible part of the canvas, in content pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Horizontal scroll offset.
    pub x: f64,
    /// Vertical scroll offset.
    pub y: f64,
    /// Visible width.
    pub width: f64,
    /// Visible height.
    pub height: f64,
}

/// The layout of the graph at the current zoom and lane visibility (TS: `g`, `vis`, `ly`,
/// `wipLane`, `wipCol`, `gw` and `gh` of the render).
#[derive(Debug, Clone, PartialEq)]
pub struct GraphMetrics {
    /// Pixel geometry.
    pub g: GraphGeometry,
    /// Visible lanes, top to bottom.
    pub vis: Vec<usize>,
    /// The y of each visible lane's centre, by lane index.
    pub lane_y: BTreeMap<usize, f64>,
    /// The lane that carries the working-changes node (the conflicted lane during the demo
    /// rebase, else HEAD's).
    pub wip_lane: usize,
    /// The column of the working-changes node (TS `maxCol(commits) + 1`).
    pub wip_col: f64,
    /// Width of the canvas.
    pub width: f64,
    /// Height of the canvas (and of the lane column).
    pub height: f64,
}

impl GraphMetrics {
    /// The layout for `s` over `index`.
    #[expect(
        clippy::cast_precision_loss,
        reason = "column and lane counts are far below 2^52"
    )]
    pub fn new(s: &AppState, index: &GraphIndex) -> Self {
        let g = geometry(s.zoom);
        let vis = s.visible_lanes();
        let lane_y = vis
            .iter()
            .enumerate()
            .map(|(k, &li)| (li, g.axis + k as f64 * g.lh + g.lh / 2.0))
            .collect();
        let wip_lane = if s.rebase.is_some() {
            demo_lane::CRLF
        } else {
            s.head
        };
        let wip_col = (index.max_col() + 1) as f64;
        let width = col_x(&g, wip_col) + TRAILING_SPACE;
        let height = g.axis + vis.len() as f64 * g.lh + BOTTOM_SPACE;
        Self {
            g,
            vis,
            lane_y,
            wip_lane,
            wip_col,
            width,
            height,
        }
    }

    /// The x of a column's centre (TS `X`).
    pub fn x(&self, col: f64) -> f64 {
        col_x(&self.g, col)
    }

    /// The y of lane `lane`'s centre, `None` when it is hidden (TS `ly.get`).
    pub fn y(&self, lane: usize) -> Option<f64> {
        self.lane_y.get(&lane).copied()
    }

    /// The top of the row of the `k`-th visible lane.
    #[expect(clippy::cast_precision_loss, reason = "lane counts are tiny")]
    pub fn row_top(&self, k: usize) -> f64 {
        self.g.axis + k as f64 * self.g.lh
    }

    /// How far past the visible edges content is planned.
    fn margin(&self) -> f64 {
        CULL_MARGIN.max(self.g.cw * CULL_COLUMNS)
    }

    /// The columns whose stars may show in `vp` (with a margin for labels and pills).
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the u32 column range first"
    )]
    pub fn column_range(&self, vp: &Viewport) -> (u32, u32) {
        let margin = self.margin();
        let to_col = |x: f64| ((x - self.g.pad_left) / self.g.cw).clamp(0.0, f64::from(u32::MAX));
        let lo = to_col(vp.x - margin).floor() as u32;
        let hi = to_col(vp.x + vp.width + margin).ceil() as u32;
        (lo, hi)
    }

    /// The width of the canvas that a viewport `width` wide scrolls through: a narrow one stops
    /// before the working-changes node leaves it.
    pub fn scroll_width(&self, width: f64) -> f64 {
        self.width.min(self.x(self.wip_col) - WIP_FROM_LEFT + width)
    }

    /// The largest horizontal scroll offset for a viewport `width` wide.
    pub fn max_scroll_x(&self, width: f64) -> f64 {
        (self.scroll_width(width) - width).max(0.0)
    }

    /// The largest vertical scroll offset for a viewport `height` high.
    pub fn max_scroll_y(&self, height: f64) -> f64 {
        (self.height - height).max(0.0)
    }
}

/// An edge between a parent and a child, with its glow (TS: the `glow` and `lines` paths).
#[derive(Debug, Clone, PartialEq)]
pub struct EdgePlan {
    /// Child commit id.
    pub child: String,
    /// Parent commit id.
    pub parent: String,
    /// The path, parent to child.
    pub path: Vec<PathCommand>,
    /// Stroke colour.
    pub color: Rgba,
    /// Line width: 2 for a highlighted lineage, else 1.4.
    pub width: f64,
    /// Line opacity: 0.1 when dimmed, else 0.85.
    pub alpha: f32,
    /// Glow opacity: 0 when dimmed, 0.6 in a highlighted lineage, else 0.26.
    pub glow_alpha: f32,
    /// True when the edge is dimmed (out of lineage, lane or search focus).
    pub dim: bool,
}

/// A dashed or dotted straight line (the working-changes link, a stash's link).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DashedLine {
    /// Start.
    pub from: Point,
    /// End.
    pub to: Point,
    /// Colour.
    pub color: Rgba,
    /// Width.
    pub width: f64,
    /// Dash and gap lengths (`stroke-dasharray`).
    pub dash: (f64, f64),
    /// Round caps (TS `strokeLinecap="round"`).
    pub round: bool,
}

/// A stash marker on its base commit (TS: `.stash-node` and its dotted link).
#[derive(Debug, Clone, PartialEq)]
pub struct StashPlan {
    /// Stash index (`stash@{i}`).
    pub index: usize,
    /// The diamond's centre.
    pub centre: Point,
    /// The dotted link from the base commit.
    pub link: DashedLine,
    /// 0.2 when another lane is hovered, else 1.
    pub alpha: f32,
    /// `stash@{0}: WIP on develop`.
    pub label: String,
}

/// What a star's one-line label says (TS `.star-stat`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StarStat {
    /// `merge`.
    Merge,
    /// `+1.9k −240`.
    Churn {
        /// `+1.9k`.
        add: String,
        /// `−240`.
        del: String,
    },
    /// Size still loading.
    Empty,
}

/// The label under a star. A merge with a chip has none: the chip says it merged.
#[derive(Debug, Clone, PartialEq)]
pub struct StarLabel {
    /// Centre x.
    pub cx: f64,
    /// Top edge.
    pub top: f64,
    /// The most it may take (`g.cw - 8`).
    pub width: f64,
    /// Content.
    pub stat: StarStat,
    /// Whether an edge from one lane to another may run behind it: it is then drawn on a
    /// ground of its own, so that it stays readable.
    pub over_edge: bool,
}

/// What kind of ref a pill shows (its icon and colours).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillKind {
    /// A tag: `sell`, raised fill, `--line2` border.
    Tag,
    /// A remote-tracking marker (`origin`, `upstream`): `cloud`, transparent, muted.
    Remote,
    /// A branch whose tip another lane owns: `fork_right`, accent tint and border.
    Branch,
    /// The name of a chain of merged work at its newest commit, on a row of merged history
    /// shared by several (Rust addition): `call_merge`, transparent, muted.
    Merged,
}

impl PillKind {
    /// The icon (TS `icon`).
    pub fn icon(self) -> IconName {
        match self {
            Self::Tag => IconName::Sell,
            Self::Remote => IconName::Cloud,
            Self::Branch => IconName::ForkRight,
            Self::Merged => IconName::CallMerge,
        }
    }

    /// Fill, text and border colours (TS `bg`, `fg`, `bd`).
    pub fn colors(self, t: &Theme) -> (Rgba, Rgba, Rgba) {
        match self {
            Self::Tag => (t.raised, t.text, t.line2),
            Self::Remote => (gitaverse_ui_theme::palette::TRANSPARENT, t.muted, t.line),
            Self::Branch => (t.accent_soft, t.text, t.accent),
            Self::Merged => (gitaverse_ui_theme::palette::TRANSPARENT, t.muted, t.line2),
        }
    }
}

/// A ref pill above a star (TS `.ref-pill`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pill {
    /// Text.
    pub text: String,
    /// Kind.
    pub kind: PillKind,
}

/// The chip of a merge commit with folded work (Rust addition,
/// [`gitaverse_ui_model::fold`]): `feature/x · 3 commits · +120 −14` in place of the star's
/// label. With less room it says `feature/x · 3`, then cuts the name; the number of commits is
/// always whole. Merges side by side (folding puts them in neighbouring columns) put their chips
/// below and above their stars in turn, so they do not cover each other.
#[derive(Debug, Clone, PartialEq)]
pub struct ChipPlan {
    /// The merge commit.
    pub merge: String,
    /// The name of the work, cut with an ellipsis where it is too long; empty in a chip too
    /// narrow for it.
    pub name: String,
    /// What follows it: `· 3 commits · +120 −14`, `· 3 commits` or `· 3`; `3` without a name.
    pub tail: String,
    /// Its accessible name and tooltip: `Show 3 commits merged from feature/x`.
    pub title: String,
    /// Centre x: the star's, or beside it when a neighbour's marks leave more room there.
    pub cx: f64,
    /// Top edge.
    pub top: f64,
    /// Width: the text's, at most two columns and up to the marks of the commits beside it
    /// (it then says less).
    pub width: f64,
}

/// A star's outer glow (TS `box-shadow: 0 0 {blur}px {spread}px {colour}{alpha}`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glow {
    /// Blur radius.
    pub blur: f64,
    /// Spread radius.
    pub spread: f64,
    /// Opacity of the lane colour.
    pub alpha: f32,
}

/// On a row of merged history shared by several chains, the name of the chain whose newest
/// commit `c` is, so each chain is labelled in the graph (none when a tag already names it).
fn merged_chain_pill(s: &AppState, c: &Commit) -> Option<Pill> {
    let lane = s.lanes.get(c.lane)?;
    if lane.names.len() < 2 || !c.tags.is_empty() {
        return None;
    }
    let k = lane.tips.iter().position(|t| *t == c.id)?;
    Some(Pill {
        text: lane.names.get(k)?.clone(),
        kind: PillKind::Merged,
    })
}

/// A star: one commit (TS: the `.star` button with its label and pills).
#[derive(Debug, Clone, PartialEq)]
pub struct StarPlan {
    /// Position in the commit list.
    pub pos: usize,
    /// 0-based place in the time order of the whole loaded history (oldest first): the
    /// accessible position in set of the star's list item, of [`GraphIndex::len`] commits
    /// (rust-coding-standards.md §15.5). AccessKit counts from 0; AT-SPI and UI Automation
    /// report it plus one.
    pub rank: usize,
    /// Commit id.
    pub id: String,
    /// Centre x.
    pub cx: f64,
    /// Centre y.
    pub cy: f64,
    /// Diameter before the hover or selection scale (TS `nodeSize`).
    pub size: f64,
    /// 1.15 hovered, 1.06 selected, else 1 (TS `transform: scale(…)`).
    pub scale: f64,
    /// Lane colour.
    pub color: Rgba,
    /// 1 in focus, else [`DIM_OPACITY`].
    pub opacity: f32,
    /// Selected (TS `aria-pressed`).
    pub selected: bool,
    /// Hovered.
    pub hovered: bool,
    /// Outer glow.
    pub glow: Glow,
    /// The label under the star, when it shows.
    pub label: Option<StarLabel>,
    /// Ref pills above the star.
    pub pills: Vec<Pill>,
    /// The chip of the work folded into this merge commit.
    pub chip: Option<ChipPlan>,
    /// Left edge of the pill row.
    pub pills_left: f64,
    /// Its width; the last pill is cut where they ask for more ([`StarPlan::pills_cut`]).
    pub pills_width: f64,
    /// Its top edge.
    pub pills_top: f64,
    /// Top edge of the area that takes its clicks.
    pub target_top: f64,
    /// The area's height: that of the drawn star, 24 px at least. Only a merge with a chip has
    /// less, where a zoomed-out row has no more room beside the chip.
    pub target_height: f64,
    /// Accessible name, one row per commit (rust-coding-standards.md §15.5, ADR-0006 decision
    /// 5): `Summary, author, relative date, refs, lane <lane>`, with a merge's folded work
    /// before the lane (`merged feature/x, 3 commits`). TS named the button
    /// `abc1234 Summary` and left the rest to the tooltip.
    pub name: String,
    /// Accessible description: the short SHA (`Commit abc1234`).
    pub description: String,
}

/// The accessible name of a star: `Summary, author, date, refs, merged, lane <lane>` (refs only
/// when the commit has some; `merged` is a merge's folded work, `merged feature/x, 3 commits`).
pub fn star_name(
    msg: &str,
    author: &str,
    date: &str,
    refs: &[&str],
    merged: Option<&str>,
    lane: &str,
) -> String {
    let mut name = format!("{msg}, {author}, {date}");
    for r in refs.iter().chain(merged.as_ref()) {
        name.push_str(", ");
        name.push_str(r);
    }
    name.push_str(", lane ");
    name.push_str(lane);
    name
}

impl StarPlan {
    /// The drawn diameter (size × scale).
    pub fn drawn_size(&self) -> f64 {
        self.size * self.scale
    }

    /// The width of the area that takes its clicks, centred on it.
    pub fn target_size(&self) -> f64 {
        self.drawn_size().max(MIN_TARGET)
    }

    /// Whether the last pill has less room than its text asks for.
    pub fn pills_cut(&self) -> bool {
        self.pills_width < row::pills_width(&self.pills)
    }

    /// Puts the click area of a star in the row `row` over it. A chip takes the clicks on
    /// itself, so the area of a star with one begins or ends there and reaches further to the
    /// other side.
    fn place_target(&mut self, row: Row) {
        let size = self.target_size();
        let (mut top, mut bottom) = (self.cy - size / 2.0, self.cy + size / 2.0);
        if let Some(chip) = &self.chip {
            let half = row.lh / 2.0;
            if chip.top < self.cy {
                top = top.max(chip.top + row::CHIP_HEIGHT);
                bottom = (top + size).min(row.y + half);
            } else {
                bottom = bottom.min(chip.top);
                top = (bottom - size).max(row.y - half);
            }
        }
        self.target_top = top;
        self.target_height = bottom - top;
    }
}

/// The pulsing ring around the selected star (TS `halo`, animation `gaHalo`).
#[derive(Debug, Clone, PartialEq)]
pub struct HaloPlan {
    /// Selected commit id (the animation restarts when it or the zoom changes).
    pub id: String,
    /// Centre x.
    pub cx: f64,
    /// Centre y.
    pub cy: f64,
    /// Diameter before the animation scale (star size + 12).
    pub size: f64,
    /// Lane colour.
    pub color: Rgba,
}

/// A month tick (TS `.tick-line` and `.tick-label`).
#[derive(Debug, Clone, PartialEq)]
pub struct TickPlan {
    /// x of the line.
    pub x: f64,
    /// `Apr 2026`.
    pub label: String,
}

/// The working-changes node and its label (TS `.wip-node`, `.wip-label`).
#[derive(Debug, Clone, PartialEq)]
pub struct WipPlan {
    /// Centre x.
    pub cx: f64,
    /// Centre y.
    pub cy: f64,
    /// Dashed border colour (`--del` during the demo rebase, else the lane colour).
    pub border: Rgba,
    /// Selected.
    pub selected: bool,
    /// The demo rebase stopped on a conflict.
    pub rebase: bool,
    /// Icon colour.
    pub icon_color: Rgba,
    /// `Conflict`, `Working changes` or `Clean`.
    pub title: String,
    /// `3 files · 2 staged`, or the conflicted path.
    pub sub: String,
}

impl WipPlan {
    /// The icon: `priority_high` during the rebase, else `edit`.
    pub fn icon(&self) -> IconName {
        if self.rebase {
            IconName::PriorityHigh
        } else {
            IconName::Edit
        }
    }
}

/// Everything one frame shows (see the module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct FramePlan {
    /// The layout.
    pub metrics: GraphMetrics,
    /// The viewport the plan was made for.
    pub viewport: Viewport,
    /// Edges.
    pub edges: Vec<EdgePlan>,
    /// The dashed link from HEAD's newest commit to the working-changes node.
    pub wip_line: Option<DashedLine>,
    /// Stash markers.
    pub stashes: Vec<StashPlan>,
    /// Stars.
    pub stars: Vec<StarPlan>,
    /// The selection halo.
    pub halo: Option<HaloPlan>,
    /// Month ticks.
    pub ticks: Vec<TickPlan>,
    /// The working-changes node.
    pub wip: Option<WipPlan>,
    /// The selected lane's band across the graph (Rust addition).
    pub lane_band: Option<LaneBand>,
}

/// A faint band across the graph in the selected lane's colour, so the lane stays marked
/// whatever the mouse does (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LaneBand {
    /// The lane index.
    pub lane: usize,
    /// Top of the lane's row, in content pixels.
    pub top: f64,
    /// The row's height.
    pub height: f64,
    /// The lane's colour; painted at [`LANE_BAND_ALPHA`].
    pub color: Rgba,
}

/// The opacity of the selected lane's band (`0x10` of 255).
pub const LANE_BAND_ALPHA: f32 = 16.0 / 255.0;

/// The selected lane's band ([`graph::selected_lane`]), when that lane is shown.
fn lane_band(s: &AppState, m: &GraphMetrics, tokens: &Theme) -> Option<LaneBand> {
    let lane = gitaverse_ui_model::graph::selected_lane(s)?;
    let k = m.vis.iter().position(|&li| li == lane)?;
    Some(LaneBand {
        lane,
        top: m.row_top(k),
        height: m.g.lh,
        color: lane_color(s, lane, tokens),
    })
}

/// The commit search of the render (TS `q` and `match`): the trimmed, lower-cased query.
#[derive(Debug, Clone)]
pub struct Search<'a> {
    q: String,
    s: &'a AppState,
}

impl<'a> Search<'a> {
    /// The search of `s`.
    pub fn new(s: &'a AppState) -> Self {
        Self {
            q: s.search.trim().to_lowercase(),
            s,
        }
    }

    /// True when a query is set.
    pub fn active(&self) -> bool {
        !self.q.is_empty()
    }

    /// True when `c` matches (always without a query; TS `match`).
    pub fn matches(&self, c: &Commit) -> bool {
        !self.active() || matches_search(c, &self.q, short_sha, |a| self.s.author(a).name)
    }

    /// True when `c` or a commit folded into it matches: a merge stands for its folded work.
    pub fn matches_drawn(&self, c: &Commit, fold: Option<&Fold>) -> bool {
        self.matches(c)
            || (self.active() && fold.is_some_and(|f| f.commits.iter().any(|x| self.matches(x))))
    }

    /// The match count line: `4 found`, empty without a query (TS `searchCount`). Folded
    /// commits count too.
    pub fn count_label(&self) -> String {
        if !self.active() {
            return String::new();
        }
        let folded = self.s.folds.iter().flat_map(|f| f.commits.iter());
        let n = self
            .s
            .commits
            .iter()
            .chain(folded)
            .filter(|c| self.matches(c))
            .count();
        format!("{n} found")
    }
}

/// The colour of lane `lane`, `--muted` when there is none or it does not parse.
pub fn lane_color(s: &AppState, lane: usize, t: &Theme) -> Rgba {
    s.lanes
        .get(lane)
        .and_then(|l| css_color(&l.color, t))
        .unwrap_or(t.muted)
}

/// The glow of a star `size` px wide (TS `glowPx` and `shadow`): modest whatever the size, so
/// big commits do not flood the lane.
pub fn star_glow(size: f64, selected: bool, hovered: bool) -> Glow {
    let glow_px = gitaverse_ui_model::demo::js_round((size * 0.5).min(14.0));
    if selected {
        Glow {
            blur: glow_px + 6.0,
            spread: 2.0,
            alpha: f32::from(0x99_u8) / 255.0,
        }
    } else if hovered {
        Glow {
            blur: glow_px + 4.0,
            spread: 1.0,
            alpha: f32::from(0x88_u8) / 255.0,
        }
    } else {
        Glow {
            blur: glow_px,
            spread: 0.0,
            alpha: f32::from(0x55_u8) / 255.0,
        }
    }
}

/// Ring offsets (percent of the gradient ray) the star body is painted with, outside in.
const RING_OFFSETS: [f32; 13] = [
    69.0, 65.0, 61.0, 57.0, 52.0, 47.0, 42.0, 36.0, 30.0, 24.0, 16.0, 10.0, 4.0,
];

/// The star body as concentric discs, outside in: radius (as a share of the diameter) and
/// colour. GPUI has no radial gradient, so the TS `radial-gradient` of [`STAR_GRADIENT`] (a
/// white core fading through the lane colour to transparent at 71 % of the farthest-corner
/// ray, which is the star's edge) is painted as discs whose stacked opacities reproduce the
/// gradient's opacity at each ring.
pub fn star_rings(lane: Rgba, core: Rgba) -> Vec<(f32, Rgba)> {
    // The gradient ray of a `circle` gradient in a square box reaches the farthest corner.
    let ray = std::f32::consts::FRAC_1_SQRT_2;
    let mut out = Vec::with_capacity(RING_OFFSETS.len());
    let mut composite = 0.0_f32;
    for (k, &offset) in RING_OFFSETS.iter().enumerate() {
        // Sample the gradient in the middle of the ring this disc adds.
        let inner = RING_OFFSETS.get(k + 1).copied().unwrap_or(0.0);
        let target = gradient_at(f32::midpoint(offset, inner), lane, core);
        let radius = (offset / 100.0 * ray).min(0.5);
        let color = if target.a >= 0.999 {
            composite = 1.0;
            target
        } else {
            // Alpha of this layer so that the stack reaches the target opacity. A ring more
            // transparent than the stack under it (the light theme's 90 % white core inside
            // the opaque lane colour) cannot be reached by adding a layer: it is painted with
            // its own opacity over the stack, which shows its colour as CSS does over the
            // background.
            let layer = if target.a <= composite {
                target.a
            } else {
                (1.0 - (1.0 - target.a) / (1.0 - composite)).clamp(0.0, 1.0)
            };
            composite = 1.0 - (1.0 - composite) * (1.0 - layer);
            Rgba { a: layer, ..target }
        };
        out.push((radius, color));
    }
    out
}

/// The colour of [`STAR_GRADIENT`] at `offset` percent.
fn gradient_at(offset: f32, lane: Rgba, core: Rgba) -> Rgba {
    let stop = |c: StarStopColor| match c {
        StarStopColor::Core => core,
        StarStopColor::Lane(a) => Rgba {
            a: f32::from(a) / 255.0,
            ..lane
        },
        StarStopColor::Transparent => Rgba { a: 0.0, ..lane },
    };
    let mut prev = STAR_GRADIENT[0];
    for &next in &STAR_GRADIENT[1..] {
        if offset <= next.0 {
            let t = ((offset - prev.0) / (next.0 - prev.0)).clamp(0.0, 1.0);
            let (a, b) = (stop(prev.1), stop(next.1));
            let lerp = |x: f32, y: f32| x + (y - x) * t;
            return Rgba {
                r: lerp(a.r, b.r),
                g: lerp(a.g, b.g),
                b: lerp(a.b, b.b),
                a: lerp(a.a, b.a),
            };
        }
        prev = next;
    }
    stop(StarStopColor::Transparent)
}

/// The state the plan depends on besides the viewport.
#[derive(Debug, Clone, Copy)]
pub struct PlanInput<'a> {
    /// The state.
    pub s: &'a AppState,
    /// The index of `s.commits`.
    pub index: &'a GraphIndex,
    /// The lineage of the hovered commit, as a mask over commit positions (TS `related`).
    pub related: Option<&'a [bool]>,
    /// The theme.
    pub theme: &'a Theme,
    /// Milliseconds since the epoch, for relative dates of real repositories.
    pub now_ms: i64,
}

/// Plans the frame of `vp` (see the module docs).
#[expect(
    clippy::too_many_lines,
    reason = "one pass per layer of the TS render, kept in its order"
)]
pub fn plan_frame(input: PlanInput<'_>, vp: Viewport) -> FramePlan {
    let PlanInput {
        s,
        index,
        related,
        theme: tokens,
        now_ms,
    } = input;
    let m = GraphMetrics::new(s, index);
    let geo = m.g;
    let search = Search::new(s);
    let hl = s.hover_lane;
    let (lo, hi) = m.column_range(&vp);
    let x_min = vp.x - m.margin();
    let x_max = vp.x + vp.width + m.margin();
    let y_visible = |y: f64| y >= vp.y - geo.lh && y <= vp.y + vp.height + geo.lh;
    let in_related = |pos: usize| related.is_none_or(|r| r.get(pos).copied().unwrap_or(false));
    // A folded commit is shown selected through its merge.
    let selected_pos = s.sel.commit_id().and_then(|id| {
        index
            .position(id)
            .or_else(|| s.fold_of(id).and_then(|f| index.position(&f.merge)))
    });

    // Edges, and the columns where one goes from lane to lane: from left, to right, top, bottom.
    let mut edges = Vec::new();
    let mut crossings: Vec<[f64; 4]> = Vec::new();
    for e in index.edges_in(lo, hi) {
        let (Some(c), Some(p)) = (s.commits.get(e.child), s.commits.get(e.parent)) else {
            continue;
        };
        let (Some(y2), Some(y1)) = (m.y(c.lane), m.y(p.lane)) else {
            continue;
        };
        let from = Point {
            x: m.x(f64::from(p.col)),
            y: y1,
        };
        let to = Point {
            x: m.x(f64::from(c.col)),
            y: y2,
        };
        // An edge stays between the lines of its two lanes.
        if y1.max(y2) + GLOW_REACH < vp.y || y1.min(y2) - GLOW_REACH > vp.y + vp.height {
            continue;
        }
        #[expect(clippy::float_cmp, reason = "TS compares lane ys exactly")]
        let same_lane = y1 == y2;
        let color = if same_lane || e.first_parent {
            lane_color(s, c.lane, tokens)
        } else {
            lane_color(s, p.lane, tokens)
        };
        if !same_lane {
            // `edge_path` bends in the column after the parent, or before the merge.
            let (left, right) = if e.first_parent {
                (from.x, to.x.min(from.x + geo.cw))
            } else {
                (from.x.max(to.x - geo.cw), to.x)
            };
            crossings.push([left, right, y1.min(y2), y1.max(y2)]);
        }
        let dim = (related.is_some() && !(in_related(e.child) && in_related(e.parent)))
            || hl.is_some_and(|h| c.lane != h && p.lane != h)
            || (search.active() && !(search.matches(c) && search.matches(p)));
        let highlighted = related.is_some();
        edges.push(EdgePlan {
            child: c.id.clone(),
            parent: p.id.clone(),
            path: edge_path(&geo, from, to, e.first_parent),
            color,
            width: if highlighted && !dim { 2.0 } else { 1.4 },
            alpha: if dim { 0.1 } else { 0.85 },
            glow_alpha: if dim {
                0.0
            } else if highlighted {
                0.6
            } else {
                0.26
            },
            dim,
        });
    }

    // The working-changes link.
    let wip_y = m.y(m.wip_lane);
    let wip_x = m.x(m.wip_col);
    let wip_line = match (wip_y, index.lane_span(m.wip_lane)) {
        (Some(y), Some((_, last))) => Some(DashedLine {
            from: Point {
                x: m.x(f64::from(last)),
                y,
            },
            to: Point {
                x: wip_x - WIP_RADIUS,
                y,
            },
            color: lane_color(s, m.wip_lane, tokens),
            width: 1.5,
            dash: (2.0, 5.0),
            round: true,
        }),
        _ => None,
    };

    // The stashes of each commit, by its position.
    let mut stashes_at: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, st) in s.stashes.iter().enumerate() {
        if let Some(pos) = index.position(&st.base) {
            stashes_at.entry(pos).or_default().push(i);
        }
    }

    // Stars.
    let markers = remote_markers(&s.lanes);
    let show_all_labels = geo.cw >= LABEL_MIN_COLUMN;
    let now = if s.repo.is_some() { now_ms } else { DEMO_NOW };
    let mut stars = Vec::new();
    // What each star puts on its row; `row::arrange` says where.
    let mut marks: Vec<Mark> = Vec::new();
    // The name and the texts of each chip, in the order of the stars.
    let mut chip_words = Vec::new();
    for (rank, pos) in index.ranked_commits_in(lo, hi) {
        let Some(c) = s.commits.get(pos) else {
            continue;
        };
        let Some(y) = m.y(c.lane) else {
            continue;
        };
        if !y_visible(y) {
            continue;
        }
        let selected = selected_pos == Some(pos);
        let hovered = s.hover_node.as_deref() == Some(c.id.as_str());
        let fold = index.fold_at(pos).and_then(|k| s.folds.get(k));
        let in_focus =
            in_related(pos) && hl.is_none_or(|h| c.lane == h) && search.matches_drawn(c, fold);
        let loaded = s.loaded_churn(&c.id);
        let size = node_size(c, loaded, s.size_by, geo.star);
        let cx = m.x(f64::from(c.col));
        let row = Row { y, lh: geo.lh };
        // The chip's place and words come with the row's arrangement below.
        let chip = fold.map(|f| {
            let churn = fold_churn(f, loaded.or(c.churn), |x| {
                churn_known(x, s.loaded_churn(&x.id)).then(|| churn(x, s.loaded_churn(&x.id)))
            });
            let tails = chip_tails(f, churn);
            let width = row::chip_width(&f.name, &row::chip_tail(&tails[0]))
                .min((geo.cw * 2.0 - 8.0).max(CHIP_MIN_WIDTH));
            chip_words.push((f.name.as_str(), tails));
            ChipPlan {
                merge: c.id.clone(),
                name: String::new(),
                tail: String::new(),
                title: if f.named {
                    format!(
                        "Show {} merged from {}",
                        commits_label(f.commits.len()),
                        f.name
                    )
                } else {
                    // `merged into main`: the message named nothing.
                    format!("Show {} {}", commits_label(f.commits.len()), f.name)
                },
                cx,
                top: row.below(size, row::CHIP_HEIGHT),
                width,
            }
        });
        let stat = if is_merge(c) {
            StarStat::Merge
        } else if churn_known(c, loaded) {
            let ch = churn(c, loaded);
            StarStat::Churn {
                add: format!("+{}", kfmt(ch.add)),
                del: format!("−{}", kfmt(ch.del)),
            }
        } else {
            StarStat::Empty
        };
        let label_max = geo.cw - 8.0;
        let label_width = row::label_width(&stat).min(label_max);
        let label = (chip.is_none() && (selected || hovered || show_all_labels)).then(|| {
            let top = row.below(size, row::LABEL_HEIGHT);
            let half = label_width / 2.0;
            StarLabel {
                cx,
                top,
                width: label_max,
                stat,
                over_edge: crossings.iter().any(|&[left, right, high, low]| {
                    left < cx + half
                        && right > cx - half
                        && high < top + row::LABEL_HEIGHT
                        && low > top
                }),
            }
        });
        let mut pills: Vec<Pill> = c
            .tags
            .iter()
            .map(|tag| Pill {
                text: tag.clone(),
                kind: PillKind::Tag,
            })
            .collect();
        pills.extend(markers.get(&c.id).into_iter().flatten().map(|name| Pill {
            text: name.clone(),
            kind: PillKind::Remote,
        }));
        pills.extend(s.refs.iter().filter(|r| r.at == c.id).map(|r| Pill {
            text: r.name.clone(),
            kind: PillKind::Branch,
        }));
        pills.extend(merged_chain_pill(s, c));
        let refs: Vec<&str> = pills.iter().map(|p| p.text.as_str()).collect();
        let merged = fold.map(fold_a11y);
        let name = star_name(
            &c.msg,
            &s.author(&c.author).name,
            &relative_date(c.ts, now),
            &refs,
            merged.as_deref(),
            s.lane_name_at(c),
        );
        let pills_width = row::pills_width(&pills);
        marks.push(Mark {
            lane: c.lane,
            col: c.col,
            cx,
            pills: pills_width,
            pills_least: row::pills_least_width(&pills),
            stashes: stashes_at.get(&pos).map_or(0, Vec::len),
            label: label_width,
            chip: chip.as_ref().map(|chip| chip.width),
        });
        stars.push(StarPlan {
            pos,
            rank,
            id: c.id.clone(),
            cx,
            cy: y,
            size,
            scale: if hovered {
                1.15
            } else if selected {
                1.06
            } else {
                1.0
            },
            color: lane_color(s, c.lane, tokens),
            opacity: if in_focus { 1.0 } else { DIM_OPACITY },
            selected,
            hovered,
            glow: star_glow(size, selected, hovered),
            label,
            pills_left: cx - pills_width / 2.0,
            pills_width,
            pills_top: row.above(size, row::PILL_HEIGHT),
            target_top: 0.0,
            target_height: 0.0,
            pills,
            chip,
            name,
            description: format!("Commit {}", short_sha(&c.id)),
        });
    }

    let node = wip_y.map(|_| (m.wip_lane, wip_x - WIP_REACH));
    let mut stashes = Vec::new();
    let mut chip_words = chip_words.into_iter();
    for (star, place) in stars.iter_mut().zip(row::arrange(&marks, geo.cw, node)) {
        let row = Row {
            y: star.cy,
            lh: geo.lh,
        };
        star.pills_left = place.pills.left;
        star.pills_width = place.pills.width;
        if let (Some(chip), Some(at)) = (&mut star.chip, place.chip) {
            chip.cx = at.cx;
            chip.width = at.width;
            if let Some((name, tails)) = chip_words.next() {
                (chip.name, chip.tail) = row::chip_text(name, &tails, at.width);
            }
            if at.above {
                chip.top = row.above(star.size, row::CHIP_HEIGHT);
            }
        }
        star.place_target(row);
        // The stash markers stand in the line of the pills, right of them.
        let Some(at_star) = stashes_at.get(&star.pos) else {
            continue;
        };
        let dim = hl.is_some_and(|h| s.commits.get(star.pos).is_some_and(|c| c.lane != h));
        for (k, &i) in at_star.iter().enumerate() {
            let Some(st) = s.stashes.get(i) else {
                continue;
            };
            let centre = Point {
                x: row::stash_centre(place.stash_left, k),
                y: star.pills_top + row::PILL_HEIGHT / 2.0,
            };
            stashes.push(StashPlan {
                index: i,
                centre,
                link: DashedLine {
                    from: Point {
                        x: star.cx,
                        y: star.cy,
                    },
                    to: centre,
                    color: tokens.muted,
                    width: 1.0,
                    dash: (1.0, 3.0),
                    round: false,
                },
                alpha: if dim { 0.2 } else { 1.0 },
                label: format!("stash@{{{i}}}: {}", st.msg),
            });
        }
    }
    // Newest stash first, as Git lists them, whatever the order of their commits.
    stashes.sort_unstable_by_key(|st| st.index);

    // The selection halo.
    let halo = match &s.sel {
        Selection::Commit(_) => selected_pos.and_then(|p| s.commits.get(p)).and_then(|c| {
            let y = m.y(c.lane)?;
            let cx = m.x(f64::from(c.col));
            (cx >= x_min && cx <= x_max).then(|| HaloPlan {
                id: c.id.clone(),
                cx,
                cy: y,
                size: node_size(c, s.loaded_churn(&c.id), s.size_by, geo.star) + 12.0,
                color: s
                    .lanes
                    .get(c.lane)
                    .and_then(|l| css_color(&l.color, tokens))
                    .unwrap_or(tokens.accent),
            })
        }),
        Selection::Wip => None,
    };

    // Month ticks (a label reaches about 80 px to the right of its line).
    let ticks = index
        .ticks_in(lo.saturating_sub(1), hi.saturating_add(1))
        .iter()
        .map(|tk| TickPlan {
            x: m.x(f64::from(tk.col)) - geo.cw / 2.0,
            label: tk.label.clone(),
        })
        .collect();

    // The working-changes node.
    let wip = wip_y.map(|cy| {
        let rebase = s.rebase.is_some();
        let lane_col = s
            .lanes
            .get(m.wip_lane)
            .and_then(|l| css_color(&l.color, tokens))
            .unwrap_or(tokens.accent);
        let count = if rebase { 1 } else { s.wip.len() };
        let staged = s
            .wip
            .iter()
            .filter(|f| f.st != StageState::Unstaged)
            .count();
        WipPlan {
            cx: wip_x,
            cy,
            border: if rebase { tokens.del } else { lane_col },
            selected: s.sel == Selection::Wip,
            rebase,
            icon_color: if rebase { tokens.del } else { lane_col },
            title: if rebase {
                "Conflict"
            } else if count > 0 {
                "Working changes"
            } else {
                "Clean"
            }
            .to_owned(),
            sub: if rebase {
                gitaverse_ui_model::demo::MERGE_PATH.to_owned()
            } else {
                format!("{count} files · {staged} staged")
            },
        }
    });

    let lane_band = lane_band(s, &m, tokens);
    FramePlan {
        lane_band,
        metrics: m,
        viewport: vp,
        edges,
        wip_line,
        stashes,
        stars,
        halo,
        ticks,
        wip,
    }
}

#[cfg(test)]
mod tests;
