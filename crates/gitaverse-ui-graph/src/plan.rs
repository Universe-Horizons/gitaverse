//! What one frame of the graph shows: the pure half of its render.
//!
//! [`plan_frame`] turns the state, the [`History`] and the scroll position into a [`FramePlan`]:
//! the rows on screen with their time, author, summary, names and changes, and beside them the
//! lines, stars, stash markers and the ring of the working changes, all in pixels of the view.
//! The view paints and lays out the plan; tests check it without a window. Only the rows on
//! screen and the links that cross them are planned, so the cost of a frame does not grow with
//! the history.

use std::collections::BTreeMap;

use gitaverse_ui_model::demo::{DEMO_NOW, churn, format_date_at, relative_date, short_sha};
use gitaverse_ui_model::fold::{chip_title, chip_tooltip, commits_label, fold_a11y, fold_churn};
use gitaverse_ui_model::graph::{
    PathCommand, Point, STAR_GRADIENT, StarStopColor, branch_a11y, branch_state, branch_tooltip,
    checks_label, churn_known, is_merge, kfmt, matches_search, node_size, remote_markers,
};
use gitaverse_ui_model::history::days::{Clock, TimeLabel};
use gitaverse_ui_model::history::geometry::{HistoryLayout, Pane, Scroll};
use gitaverse_ui_model::history::{History, Link, LinkKind, Row, Standing};
use gitaverse_ui_model::{AppState, Commit, Fold, LaneKind, Selection, SizeBy, StageState};
use gitaverse_ui_theme::{IconName, Theme, css_color, palette};
use gpui::Rgba;

use crate::index::GraphIndex;
use crate::names::{Measure, Name, NameKind, Names, TextRole, fit};

/// Opacity of a star, its names and its lines that are not in focus.
pub const DIM_OPACITY: f32 = 0.18;
/// Opacity of the text of a row that is not in focus: still readable.
pub const DIM_TEXT: f32 = 0.45;
/// Between the summary and the names.
const NAMES_GAP: f64 = 14.0;
/// Between the title of the working changes and what follows it.
pub(crate) const NOTE_GAP: f64 = 10.0;
/// Between the names and the dotted line to the star, and between that line and the star.
const LEADER_GAP: f64 = 6.0;
/// Between the edge of the lanes and the middle of an arrow towards a star out of view.
const ARROW_INSET: f64 = 9.0;
/// The room of an arrow around its middle.
pub(crate) const ARROW_RADIUS: f64 = 7.0;
/// The selection's ring is this much wider than the star before it pulses.
const HALO_ROOM: f64 = 8.0;
/// How strong the band of the picked row is in the colour of its lane.
const BAND_ALPHA: f32 = 0.16;

/// The part of the history on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// How far it is scrolled.
    pub scroll: Scroll,
    /// Width of the pane.
    pub width: f64,
    /// Height of the rows' area.
    pub height: f64,
}

/// The state the plan depends on besides the view.
#[derive(Clone, Copy)]
pub struct PlanInput<'a> {
    /// The state.
    pub s: &'a AppState,
    /// Where its commits stand.
    pub history: &'a History,
    /// The index of its commits.
    pub index: &'a GraphIndex,
    /// The lineage of the hovered commit, as a mask over commit positions.
    pub related: Option<&'a [bool]>,
    /// The theme.
    pub theme: &'a Theme,
    /// The time now and the local time zone.
    pub clock: Clock<'a>,
    /// Measures texts.
    pub measure: Measure<'a>,
}

impl std::fmt::Debug for PlanInput<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlanInput").finish_non_exhaustive()
    }
}

/// The columns of the pane for the history of `s`.
pub fn layout_of(s: &AppState, history: &History, clock: &Clock<'_>, width: f64) -> HistoryLayout {
    HistoryLayout::new(Pane {
        zoom: s.zoom,
        width,
        columns: history.columns(),
        years: history.shows_years(&s.commits, clock),
    })
}

/// "Now" for the graph of `s`: the demo has a time of its own.
pub fn now_for(s: &AppState, now_ms: i64) -> i64 {
    if s.repo.is_some() { now_ms } else { DEMO_NOW }
}

/// Whether older commits can be loaded: the last row offers it.
pub fn has_older(s: &AppState) -> bool {
    s.repo.as_ref().is_none_or(|r| !r.complete)
}

/// How many rows the list has, with the one that loads older commits.
pub fn row_count(s: &AppState, history: &History) -> usize {
    history.rows().len() + usize::from(has_older(s))
}

/// A line of the graph with its glow.
#[derive(Debug, Clone, PartialEq)]
pub struct LinePlan {
    /// What it links.
    pub link: Link,
    /// The part of it near the view.
    pub path: Vec<PathCommand>,
    /// Stroke colour.
    pub color: Rgba,
    /// Line width: 2 for a highlighted lineage, else 1.4.
    pub width: f64,
    /// Line opacity: 0.1 when dimmed, else 0.85.
    pub alpha: f32,
    /// Glow opacity: 0 when dimmed, 0.6 in a highlighted lineage, else 0.26.
    pub glow_alpha: f32,
    /// Dash and gap, for the working changes and stashes.
    pub dash: Option<(f64, f64)>,
    /// The upper and lower end of the part that fades out, below the path.
    pub fade: Option<(Point, Point)>,
    /// It ends on a line of its branch that runs on: its glow fades out over this height above
    /// that point. Both glows together would end with an edge.
    pub glow_ends: Option<f64>,
}

impl LinePlan {
    /// The part of the path with the whole glow, and the one where the glow fades out downwards.
    pub fn glow_parts(&self) -> (Vec<PathCommand>, Vec<PathCommand>) {
        let (Some(height), Some((&last, before))) = (self.glow_ends, self.path.split_last()) else {
            return (self.path.clone(), Vec::new());
        };
        let Some(
            &(PathCommand::MoveTo(from)
            | PathCommand::LineTo(from)
            | PathCommand::CubicTo(_, _, from)),
        ) = before.last()
        else {
            return (self.path.clone(), Vec::new());
        };
        match last {
            PathCommand::LineTo(end) if end.y - from.y > height => {
                let turn = Point {
                    x: end.x,
                    y: end.y - height,
                };
                let mut whole = before.to_vec();
                whole.push(PathCommand::LineTo(turn));
                (whole, vec![PathCommand::MoveTo(turn), last])
            }
            _ => {
                let whole = if before.len() > 1 {
                    before.to_vec()
                } else {
                    Vec::new()
                };
                (whole, vec![PathCommand::MoveTo(from), last])
            }
        }
    }
}

/// The dotted line from the names of a row to its star.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeaderPlan {
    /// Its y.
    pub y: f64,
    /// Where it starts.
    pub from: f64,
    /// Where it ends.
    pub to: f64,
    /// The lane's colour.
    pub color: Rgba,
    /// Its opacity.
    pub alpha: f32,
}

/// The arrow at the edge of the lanes in a row whose star is scrolled out of view there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArrowPlan {
    /// Its centre.
    pub x: f64,
    /// See [`x`](Self::x).
    pub y: f64,
    /// The star is further right, else further left.
    pub right: bool,
    /// The lane's colour.
    pub color: Rgba,
    /// Its opacity.
    pub alpha: f32,
}

/// The marker of a stash.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StashPlan {
    /// Stash index (`stash@{i}`).
    pub index: usize,
    /// The diamond's centre.
    pub cx: f64,
    /// See [`cx`](Self::cx).
    pub cy: f64,
    /// Its opacity.
    pub alpha: f32,
}

/// What the Changes column of a commit says.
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
    /// `3 files`, when the stars are sized by files.
    Files(String),
    /// Size still loading.
    Empty,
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

/// A star: one commit.
#[derive(Debug, Clone, PartialEq)]
pub struct StarPlan {
    /// Commit id.
    pub id: String,
    /// Its row.
    pub row: usize,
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
    /// Outer glow.
    pub glow: Glow,
}

impl StarPlan {
    /// The drawn diameter (size × scale).
    pub fn drawn_size(&self) -> f64 {
        self.size * self.scale
    }
}

/// The pulsing ring around the picked star (TS `halo`, animation `gaHalo`).
#[derive(Debug, Clone, PartialEq)]
pub struct HaloPlan {
    /// Selected commit id (the animation restarts when it or the zoom changes).
    pub id: String,
    /// Centre x.
    pub cx: f64,
    /// Centre y.
    pub cy: f64,
    /// Diameter before the animation scale.
    pub size: f64,
    /// Lane colour.
    pub color: Rgba,
}

/// The ring of the working changes in HEAD's column.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WipPlan {
    /// Centre x.
    pub cx: f64,
    /// Centre y.
    pub cy: f64,
    /// Diameter.
    pub size: f64,
    /// Colour of the ring and its icon (`--del` during the demo rebase, else the lane's).
    pub color: Rgba,
    /// Selected.
    pub selected: bool,
    /// The demo rebase stopped on a conflict.
    pub rebase: bool,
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

/// The author of a row.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthorPlan {
    /// The full name.
    pub name: String,
    /// `LF`.
    pub initials: String,
    /// Their colour.
    pub color: Rgba,
}

/// What a click on a row does and which elements it has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKind {
    /// The working changes.
    Wip,
    /// A stash, by its index.
    Stash(usize),
    /// A commit, by its id.
    Commit(String),
}

/// One row of the list.
#[derive(Debug, Clone, PartialEq)]
pub struct RowPlan {
    /// Its place in the list, 0 on top.
    pub index: usize,
    /// What it shows.
    pub kind: RowKind,
    /// Its top edge in the view.
    pub top: f64,
    /// The Time column.
    pub time: TimeLabel,
    /// The full date and time; empty for the working changes and a stash.
    pub date: String,
    /// The author; the working changes and stashes have none.
    pub author: Option<AuthorPlan>,
    /// The summary, the stash's message or the title of the working changes.
    pub summary: String,
    /// `3 files · 1 staged` after the title of the working changes.
    pub note: Option<String>,
    /// The room of the summary and the note.
    pub summary_width: f64,
    /// The summary has less room than it asks for: its tooltip shows it whole.
    pub summary_cut: bool,
    /// A merge, or a commit without a message: its summary is muted.
    pub muted: bool,
    /// The names at the right end of the text.
    pub names: Names,
    /// The Changes column.
    pub stat: StarStat,
    /// The lane it belongs to.
    pub lane: usize,
    /// The lane's colour.
    pub color: Rgba,
    /// The selection's band, in the lane's colour.
    pub band: Option<Rgba>,
    /// Selected.
    pub selected: bool,
    /// Opacity of its text.
    pub opacity: f32,
    /// Accessible name: `Summary, author, relative date, refs, lane <lane>`, with a merge's
    /// folded work before the lane (rust-coding-standards.md §15.5).
    pub label: String,
    /// Accessible description: `Commit abc1234`.
    pub description: String,
}

/// The mark in the line of titles above a lane that comes from above the view.
#[derive(Debug, Clone, PartialEq)]
pub struct MarkPlan {
    /// The lane.
    pub lane: usize,
    /// Its column.
    pub column: usize,
    /// Its x in the view.
    pub x: f64,
    /// Its colour.
    pub color: Rgba,
    /// The newest commit of the branch, where a click goes; `None` goes to the working changes.
    pub newest: Option<String>,
    /// The branch and how it stands.
    pub title: String,
}

/// Everything one frame shows (see the module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct FramePlan {
    /// The columns.
    pub layout: HistoryLayout,
    /// The view the plan was made for.
    pub view: View,
    /// How many rows the list has.
    pub count: usize,
    /// The rows on screen.
    pub rows: Vec<RowPlan>,
    /// The top edge of the row that loads older commits, when it is on screen.
    pub older: Option<f64>,
    /// The lines.
    pub lines: Vec<LinePlan>,
    /// The dotted lines from the names to the stars.
    pub leaders: Vec<LeaderPlan>,
    /// The arrows towards the stars that are out of view sideways.
    pub arrows: Vec<ArrowPlan>,
    /// The stash markers.
    pub stashes: Vec<StashPlan>,
    /// The stars.
    pub stars: Vec<StarPlan>,
    /// The ring around the picked star.
    pub halo: Option<HaloPlan>,
    /// The ring of the working changes.
    pub wip: Option<WipPlan>,
    /// The marks in the line of titles.
    pub marks: Vec<MarkPlan>,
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

/// Plans the frame of `view` (see the module docs).
pub fn plan_frame(input: PlanInput<'_>, view: View) -> FramePlan {
    Planner::new(input, view).plan()
}

/// What every part of the plan asks for.
struct Planner<'a> {
    input: PlanInput<'a>,
    s: &'a AppState,
    view: View,
    layout: HistoryLayout,
    search: Search<'a>,
    /// The picked commit; a folded one is shown at its merge.
    selected: Option<usize>,
    /// The remotes that point at each commit.
    remotes: BTreeMap<String, Vec<String>>,
}

impl<'a> Planner<'a> {
    fn new(input: PlanInput<'a>, view: View) -> Self {
        let s = input.s;
        let selected = s
            .sel
            .commit_id()
            .and_then(|id| input.index.position(s.drawn_id(id)));
        Self {
            input,
            s,
            view,
            layout: layout_of(s, input.history, &input.clock, view.width),
            search: Search::new(s),
            selected,
            remotes: remote_markers(&s.lanes),
        }
    }

    fn plan(&self) -> FramePlan {
        let history = self.input.history;
        let count = row_count(self.s, history);
        let shown = self
            .layout
            .rows_in(self.view.scroll.rows, self.view.height, count);
        // The first row of which more than half shows is the one that says its day. The names
        // above it can't be read, so their lanes have marks.
        let first =
            shown.start + usize::from(self.layout.row_y(shown.start, self.view.scroll.rows) < 0.0);
        let rows: Vec<RowPlan> = shown
            .clone()
            .filter_map(|row| self.row(row, row == first))
            .collect();
        let stars = shown
            .clone()
            .filter_map(|row| match history.rows().get(row)? {
                Row::Commit(pos) => self.star(*pos),
                _ => None,
            })
            .collect();
        let last = shown.end.saturating_sub(1);
        let lines = history
            .links_in(shown.start, last)
            .into_iter()
            .filter_map(|link| self.line(link, &shown))
            .collect();
        FramePlan {
            layout: self.layout,
            view: self.view,
            count,
            older: (has_older(self.s) && shown.end == count && count > 0)
                .then(|| self.top(count - 1)),
            leaders: rows.iter().filter_map(|row| self.leader(row)).collect(),
            arrows: rows.iter().filter_map(|row| self.arrow(row)).collect(),
            lines,
            stashes: rows
                .iter()
                .filter_map(|row| self.stash_marker(row))
                .collect(),
            stars,
            halo: self.halo(),
            wip: self.wip_ring(),
            marks: history
                .lanes_from_above(first)
                .iter()
                .filter_map(|at| self.mark(at))
                .collect(),
            rows,
        }
    }

    fn top(&self, row: usize) -> f64 {
        self.layout.row_y(row, self.view.scroll.rows) - self.layout.row / 2.0
    }

    fn x(&self, column: usize) -> f64 {
        self.layout.column_x(column, self.view.scroll.lanes)
    }

    fn color(&self, lane: usize) -> Rgba {
        lane_color(self.s, lane, self.input.theme)
    }

    fn in_lineage(&self, pos: usize) -> bool {
        self.input
            .related
            .is_none_or(|r| r.get(pos).copied().unwrap_or(false))
    }

    fn fold_of(&self, pos: usize) -> Option<&'a Fold> {
        self.s.folds.get(self.input.index.fold_at(pos)?)
    }

    fn in_focus(&self, pos: usize, c: &Commit) -> bool {
        self.in_lineage(pos)
            && self.s.hover_lane.is_none_or(|lane| lane == c.lane)
            && self.search.matches_drawn(c, self.fold_of(pos))
    }

    fn row(&self, index: usize, first: bool) -> Option<RowPlan> {
        let kind = *self.input.history.rows().get(index)?;
        let mut row = match kind {
            Row::Wip => self.wip_row(),
            Row::Stash(i) => self.stash_row(index, i)?,
            Row::Commit(pos) => self.commit_row(pos)?,
        };
        row.index = index;
        row.top = self.top(index);
        row.time = self
            .input
            .history
            .time_label(&self.s.commits, index, first, &self.input.clock);
        let measure = self.input.measure;
        let room = self.layout.text.width;
        let used = if row.names.width > 0.0 {
            row.names.width + NAMES_GAP
        } else {
            0.0
        };
        row.summary_width = (room - used).max(0.0);
        let role = if row.kind == RowKind::Wip {
            TextRole::Title
        } else {
            TextRole::Summary
        };
        row.summary_cut = measure(role, &row.summary) > row.summary_width;
        row.band = row.selected.then_some(Rgba {
            a: row.color.a * BAND_ALPHA,
            ..row.color
        });
        Some(row)
    }

    /// A row with the parts every kind has in common.
    fn blank(&self, kind: RowKind, lane: usize) -> RowPlan {
        RowPlan {
            index: 0,
            kind,
            top: 0.0,
            time: TimeLabel::default(),
            date: String::new(),
            author: None,
            summary: String::new(),
            note: None,
            summary_width: 0.0,
            summary_cut: false,
            muted: false,
            names: Names::default(),
            stat: StarStat::Empty,
            lane,
            color: self.color(lane),
            band: None,
            selected: false,
            opacity: 1.0,
            label: String::new(),
            description: String::new(),
        }
    }

    fn wip_row(&self) -> RowPlan {
        let s = self.s;
        let lane = s.wip_lane();
        let rebase = s.rebase.is_some();
        let staged = s
            .wip
            .iter()
            .filter(|f| f.st != StageState::Unstaged)
            .count();
        let title = if rebase {
            "Conflict"
        } else {
            "Working changes"
        };
        let note = if rebase {
            Some(gitaverse_ui_model::demo::MERGE_PATH.to_owned())
        } else {
            Some(match s.wip.len() {
                0 => "none".to_owned(),
                1 => format!("1 file · {staged} staged"),
                n => format!("{n} files · {staged} staged"),
            })
        };
        // A branch without commits of its own has its name here.
        let names = if self.input.index.newest_of(lane).is_none() {
            let measure = self.input.measure;
            let note = note
                .as_deref()
                .map_or(0.0, |note| NOTE_GAP + measure(TextRole::Mono, note));
            self.fit(
                self.branch_names(lane, s.lane_name(lane)),
                (measure(TextRole::Title, title) + note).ceil(),
            )
        } else {
            Names::default()
        };
        let mut label = "Working changes".to_owned();
        for part in (title != label)
            .then_some(title)
            .into_iter()
            .chain(note.as_deref())
        {
            label.push_str(", ");
            label.push_str(part);
        }
        RowPlan {
            summary: title.to_owned(),
            note,
            names,
            selected: s.sel == Selection::Wip,
            label,
            description: format!("On {}", s.lane_name(lane)),
            ..self.blank(RowKind::Wip, lane)
        }
    }

    fn stash_row(&self, index: usize, i: usize) -> Option<RowPlan> {
        let stash = self.s.stashes.get(i)?;
        // It stands above the commit it was made on, or above the merge that holds that one.
        let base = self
            .input
            .history
            .rows()
            .iter()
            .skip(index)
            .find_map(|r| match r {
                Row::Commit(pos) => Some(*pos),
                _ => None,
            })?;
        let c = self.s.commits.get(base)?;
        Some(RowPlan {
            summary: stash.msg.clone(),
            muted: true,
            opacity: if self.in_focus(base, c) {
                1.0
            } else {
                DIM_TEXT
            },
            label: format!("stash@{{{i}}}: {}", stash.msg),
            description: format!("Made on {}", self.s.commit(&stash.base).unwrap_or(c).msg),
            ..self.blank(RowKind::Stash(i), c.lane)
        })
    }

    fn commit_row(&self, pos: usize) -> Option<RowPlan> {
        let s = self.s;
        let c = s.commits.get(pos)?;
        let clock = &self.input.clock;
        let author = s.author(&c.author);
        let committed = c.committed_at();
        let fold = self.fold_of(pos);
        let refs: Vec<&str> = c
            .tags
            .iter()
            .chain(self.remotes.get(&c.id).into_iter().flatten())
            .chain(s.refs.iter().filter(|r| r.at == c.id).map(|r| &r.name))
            .map(String::as_str)
            .collect();
        let label = star_name(
            c.summary(),
            &author.name,
            &relative_date(c.ts, clock.now_ms),
            &refs,
            fold.map(fold_a11y).as_deref(),
            s.lane_name_at(c),
        );
        Some(RowPlan {
            date: format_date_at(committed, (clock.offset_minutes)(committed)),
            author: Some(AuthorPlan {
                name: author.name,
                initials: s.initials(&c.author),
                color: css_color(&author.color, self.input.theme)
                    .unwrap_or(palette::UNKNOWN_AUTHOR),
            }),
            summary: c.summary().to_owned(),
            muted: is_merge(c) || !c.has_message(),
            names: self.fit(
                self.commit_names(pos, c),
                (self.input.measure)(TextRole::Summary, c.summary()).ceil(),
            ),
            stat: self.stat(c),
            selected: self.selected == Some(pos),
            opacity: if self.in_focus(pos, c) { 1.0 } else { DIM_TEXT },
            label,
            description: format!("Commit {}", short_sha(&c.id)),
            ..self.blank(RowKind::Commit(c.id.clone()), c.lane)
        })
    }

    fn stat(&self, c: &Commit) -> StarStat {
        let loaded = self.s.loaded_churn(&c.id);
        if is_merge(c) {
            return StarStat::Merge;
        }
        if !churn_known(c, loaded) {
            return StarStat::Empty;
        }
        let ch = churn(c, loaded);
        if self.s.size_by == SizeBy::Files {
            let files = if ch.files == 1 { "file" } else { "files" };
            return StarStat::Files(format!("{} {files}", ch.files));
        }
        StarStat::Churn {
            add: format!("+{}", kfmt(ch.add)),
            del: format!("−{}", kfmt(ch.del)),
        }
    }

    /// Gives `names` their room beside a summary of width `summary`.
    fn fit(&self, names: Vec<Name>, summary: f64) -> Names {
        let max = self.layout.names_max(summary + NAMES_GAP) - NAMES_GAP;
        fit(names, max.max(0.0), self.input.measure)
    }

    /// The branch `name` of lane `lane` with its conflict, pull request and state.
    fn branch_names(&self, lane: usize, name: &str) -> Vec<Name> {
        let Some(l) = self.s.lanes.get(lane) else {
            return Vec::new();
        };
        let head = lane == self.s.wip_lane();
        // `HEAD (1a2b3c4)`: the pill has its HEAD mark already.
        let text = (head && l.kind == Some(LaneKind::Detached))
            .then(|| name.strip_prefix("HEAD (")?.strip_suffix(')'))
            .flatten()
            .unwrap_or(name);
        let own = Name {
            label: branch_a11y(name, l, head),
            ..Name::new(
                NameKind::Own { lane, head },
                text,
                branch_tooltip(name, l, head),
            )
        };
        // Merged work can have the name of a branch, but it is none.
        let local = matches!(l.kind, Some(LaneKind::Local) | None);
        let mut out = vec![if local { self.marked(own, name) } else { own }];
        if l.conflict.is_some() && self.s.rebase.is_none() {
            out.push(Name {
                label: "1 conflict".to_owned(),
                ..Name::new(
                    NameKind::Conflict { lane },
                    "1 conflict",
                    "Conflicts with main in 1 file — rebase now",
                )
            });
        }
        if let Some(number) = l.pr {
            out.push(Name::new(
                NameKind::PullRequest(number),
                format!("#{number}"),
                format!("Pull request #{number}, {}", checks_label(number)),
            ));
        }
        let state = branch_state(l);
        if !state.is_empty() {
            out.push(Name::new(NameKind::State, state.clone(), state));
        }
        out
    }

    /// `pill` of the local branch `branch`, marked when another worktree uses that.
    fn marked(&self, pill: Name, branch: &str) -> Name {
        match self.s.worktree_of_branch(branch) {
            Some(worktree) => pill.used_in(worktree),
            None => pill,
        }
    }

    /// The names of a commit, the most important first.
    fn commit_names(&self, pos: usize, c: &Commit) -> Vec<Name> {
        let s = self.s;
        let lane = s.lanes.get(c.lane);
        let shared = lane
            .is_some_and(|l| l.kind == Some(LaneKind::Overflow))
            .then_some(c.lane);
        let mut names = Vec::new();
        // Its own branch: on a row of merged work each name has its newest commit.
        let own = lane.and_then(|l| {
            if let Some(k) = l.tips.iter().position(|tip| *tip == c.id) {
                return l.names.get(k).map(String::as_str);
            }
            let newest = self.input.index.newest_of(c.lane) == Some(pos);
            (newest && l.tips.is_empty() && shared.is_none()).then_some(l.name.as_str())
        });
        if let Some(name) = own {
            names.extend(self.branch_names(c.lane, name));
        }
        for r in s.refs.iter().filter(|r| r.at == c.id) {
            let pill = Name::new(
                NameKind::Branch { shared },
                r.name.clone(),
                match lane {
                    Some(l) if shared.is_some() => branch_tooltip(&r.name, l, false),
                    _ => r.name.clone(),
                },
            );
            names.push(self.marked(pill, &r.name));
        }
        for tag in &c.tags {
            names.push(Name::new(NameKind::Tag, tag.clone(), format!("Tag {tag}")));
        }
        if let Some(fold) = self.fold_of(pos) {
            let size = fold_churn(fold, self.s.loaded_churn(&c.id).or(c.churn), |x| {
                let loaded = s.loaded_churn(&x.id);
                churn_known(x, loaded).then(|| churn(x, loaded))
            });
            names.push(Name {
                label: chip_title(fold),
                ..Name::new(
                    NameKind::Fold,
                    commits_label(fold.commits.len()),
                    chip_tooltip(fold, size),
                )
            });
        }
        // A branch that says nothing about ahead and behind is where its remote is, and one that
        // only the remote has is named after it.
        let even = own.is_some()
            && lane.is_some_and(|l| {
                l.remote.as_ref() == Some(&c.id)
                    && (branch_state(l).is_empty() || l.kind == Some(LaneKind::Remote))
            });
        for remote in self.remotes.get(&c.id).into_iter().flatten() {
            if !(even && remote == "origin") {
                names.push(Name::new(
                    NameKind::Remote,
                    remote.clone(),
                    format!("{remote} is here"),
                ));
            }
        }
        names
    }

    fn star(&self, pos: usize) -> Option<StarPlan> {
        let c = self.s.commits.get(pos)?;
        let place = self.input.history.place(pos)?;
        let selected = self.selected == Some(pos);
        let hovered = self.s.hover_node.as_deref() == Some(c.id.as_str());
        let size = node_size(
            c,
            self.s.loaded_churn(&c.id),
            self.s.size_by,
            self.layout.star,
        );
        Some(StarPlan {
            id: c.id.clone(),
            row: place.row,
            cx: self.x(place.column),
            cy: self.layout.row_y(place.row, self.view.scroll.rows),
            size,
            scale: if hovered {
                1.15
            } else if selected {
                1.06
            } else {
                1.0
            },
            color: self.color(c.lane),
            opacity: if self.in_focus(pos, c) {
                1.0
            } else {
                DIM_OPACITY
            },
            glow: star_glow(size, selected, hovered),
        })
    }

    fn line(&self, link: &Link, shown: &std::ops::Range<usize>) -> Option<LinePlan> {
        let ends = [link.child, link.parent];
        let commits = || {
            ends.iter()
                .flatten()
                .filter_map(|&p| Some((p, self.s.commits.get(p)?)))
        };
        let related = self.input.related.is_some();
        let dashed = matches!(link.kind, LinkKind::Wip | LinkKind::Stash);
        let dim = (related && !commits().all(|(p, _)| self.in_lineage(p)))
            || self
                .s
                .hover_lane
                .is_some_and(|lane| link.lane != lane && commits().all(|(_, c)| c.lane != lane))
            || (self.search.active()
                && !commits().all(|(p, c)| self.search.matches_drawn(c, self.fold_of(p))));
        let path = self
            .layout
            .link_path(link, shown, self.view.scroll, related && !dim);
        let fade = self.layout.fade(link, shown, self.view.scroll);
        let meets = link.joins < link.to.row && link.joins <= shown.end && !(related && !dim);
        if path.is_empty() && fade.is_none() {
            return None;
        }
        let color = if link.kind == LinkKind::Stash {
            self.input.theme.muted
        } else {
            self.color(link.lane)
        };
        Some(LinePlan {
            link: *link,
            path,
            color,
            width: if related && !dim { 2.0 } else { 1.4 },
            alpha: if dim { 0.1 } else { 0.85 },
            glow_alpha: if dim || dashed {
                0.0
            } else if related {
                0.6
            } else {
                0.26
            },
            dash: match link.kind {
                LinkKind::Wip => Some((3.0, 4.0)),
                LinkKind::Stash => Some((2.0, 3.0)),
                _ => None,
            },
            fade,
            glow_ends: meets.then_some(self.layout.row),
        })
    }

    fn leader(&self, row: &RowPlan) -> Option<LeaderPlan> {
        if !row.names.have_leader() {
            return None;
        }
        let radius = match self.input.history.rows().get(row.index)? {
            Row::Commit(pos) => self.star(*pos)?.drawn_size() / 2.0,
            _ => self.layout.star / 2.0,
        };
        let lanes = self.layout.lanes;
        let from = lanes.x + LEADER_GAP;
        let end = lanes.x + lanes.width - ARROW_INSET - ARROW_RADIUS;
        let to = (self.star_x(row)? - radius).min(end) - LEADER_GAP / 2.0;
        (to > from).then_some(LeaderPlan {
            y: self.layout.row_y(row.index, self.view.scroll.rows),
            from,
            to,
            color: row.color,
            alpha: row.opacity,
        })
    }

    /// The x of the star, the ring or the diamond of `row`, also out of view.
    fn star_x(&self, row: &RowPlan) -> Option<f64> {
        let history = self.input.history;
        let column = match &row.kind {
            RowKind::Commit(id) => history.place(self.input.index.position(id)?)?.column,
            RowKind::Wip => history.wip_place()?.column,
            RowKind::Stash(i) => history.stash_column(*i)?,
        };
        Some(self.x(column))
    }

    /// With many branches the star of a row may be scrolled out of view sideways: an arrow says on
    /// which side it is.
    fn arrow(&self, row: &RowPlan) -> Option<ArrowPlan> {
        let x = self.star_x(row)?;
        let lanes = self.layout.lanes;
        let (left, right) = (lanes.x, lanes.x + lanes.width);
        (!(left..=right).contains(&x)).then(|| ArrowPlan {
            x: if x > right {
                right - ARROW_INSET
            } else {
                left + ARROW_INSET
            },
            y: self.layout.row_y(row.index, self.view.scroll.rows),
            right: x > right,
            color: row.color,
            alpha: row.opacity,
        })
    }

    fn stash_marker(&self, row: &RowPlan) -> Option<StashPlan> {
        let RowKind::Stash(index) = row.kind else {
            return None;
        };
        let column = self.input.history.stash_column(index)?;
        Some(StashPlan {
            index,
            cx: self.x(column),
            cy: self.layout.row_y(row.index, self.view.scroll.rows),
            alpha: row.opacity,
        })
    }

    fn halo(&self) -> Option<HaloPlan> {
        let star = self.star(self.selected?)?;
        let near = -self.layout.row..=self.view.height + self.layout.row;
        near.contains(&star.cy).then_some(HaloPlan {
            size: star.size + HALO_ROOM,
            id: star.id,
            cx: star.cx,
            cy: star.cy,
            color: star.color,
        })
    }

    fn wip_ring(&self) -> Option<WipPlan> {
        let place = self.input.history.wip_place()?;
        let cy = self.layout.row_y(place.row, self.view.scroll.rows);
        let rebase = self.s.rebase.is_some();
        (cy > -self.layout.row).then_some(WipPlan {
            cx: self.x(place.column),
            cy,
            size: self.layout.star,
            color: if rebase {
                self.input.theme.del
            } else {
                self.color(self.s.wip_lane())
            },
            selected: self.s.sel == Selection::Wip,
            rebase,
        })
    }

    fn mark(&self, at: &Standing) -> Option<MarkPlan> {
        let l = self.s.lanes.get(at.lane)?;
        let newest = at.newest.and_then(|pos| self.s.commits.get(pos));
        let x = self.x(at.column);
        let lanes = self.layout.lanes;
        (lanes.x..lanes.x + lanes.width)
            .contains(&x)
            .then(|| MarkPlan {
                lane: at.lane,
                column: at.column,
                x,
                color: self.color(at.lane),
                newest: newest.map(|c| c.id.clone()),
                title: standing_title(self.s, at, l),
            })
    }
}

/// The name of the branch that stands in a column, and how it stands: `feature/x, 2 ahead`.
pub fn standing_title(s: &AppState, at: &Standing, l: &gitaverse_ui_model::Lane) -> String {
    let newest = at.newest.and_then(|pos| s.commits.get(pos));
    // A row that branches share is named after the one whose line this is.
    let name = newest
        .filter(|_| l.names.len() > 1)
        .and_then(|c| {
            s.refs
                .iter()
                .find(|r| r.at == c.id)
                .map(|r| r.name.as_str())
                .or_else(|| (!l.tips.is_empty()).then(|| s.lane_name_at(c)))
        })
        .unwrap_or(&l.name);
    branch_a11y(name, l, at.lane == s.wip_lane())
}

/// What pointing at the line of a branch says: its name and how it stands, and where it started
/// when that is on a hidden branch, because the line then ends in nothing.
pub fn line_title(s: &AppState, at: &Standing, l: &gitaverse_ui_model::Lane) -> String {
    let title = standing_title(s, at, l);
    match at.hidden_base.and_then(|pos| s.commits.get(pos)) {
        Some(base) => format!(
            "{title}\nStarted from {}, which is hidden",
            s.lane_name_at(base)
        ),
        None => title,
    }
}

#[cfg(test)]
pub(crate) mod tests;
