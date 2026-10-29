//! The "Universe" commit graph: the port of `apps/desktop/src/model/graph.ts`.
//!
//! Time runs left to right (one column per commit), one horizontal lane per branch. These are
//! pure helpers: geometry at a zoom level, lane heads and lane commits, star sizes and classes,
//! lane visibility, lineage, edge paths, month ticks, remote markers, labels and commit search.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use crate::demo::{churn, civil_utc, is_object_id, js_round, month_name};
use crate::state::SizeBy;
use crate::types::{Churn, Commit, Lane, LaneKind};

/// Row height of the graph (TS `Density`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Density {
    /// `comfortable` (default).
    #[default]
    Comfortable,
    /// `compact`.
    Compact,
}

/// Pixel geometry of the graph at a zoom level (TS `GraphGeometry`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphGeometry {
    /// Column width.
    pub cw: f64,
    /// Lane height.
    pub lh: f64,
    /// Height of the month axis at the top.
    pub axis: f64,
    /// Left padding before column 0.
    pub pad_left: f64,
    /// Zoom level.
    pub zoom: f64,
}

/// Smallest zoom (TS `MIN_ZOOM`).
pub const MIN_ZOOM: f64 = 0.5;
/// Largest zoom (TS `MAX_ZOOM`).
pub const MAX_ZOOM: f64 = 3.0;
const BASE_CW: f64 = 96.0;
/// Left padding before column 0 (TS `GRAPH_PAD_LEFT`).
pub const GRAPH_PAD_LEFT: f64 = 48.0;
/// Height of the month axis.
pub const GRAPH_AXIS: f64 = 40.0;

/// The geometry at `zoom` (TS `geometry`).
pub fn geometry(zoom: f64, density: Density) -> GraphGeometry {
    let base = match density {
        Density::Compact => 104.0,
        Density::Comfortable => 128.0,
    };
    GraphGeometry {
        cw: BASE_CW * zoom,
        lh: js_round(base * (0.6 + 0.4 * zoom)),
        axis: GRAPH_AXIS,
        pad_left: GRAPH_PAD_LEFT,
        zoom,
    }
}

/// `z` within [`MIN_ZOOM`]..=[`MAX_ZOOM`] (TS `clampZoom`).
pub fn clamp_zoom(z: f64) -> f64 {
    z.clamp(MIN_ZOOM, MAX_ZOOM)
}

/// The x of a column's centre (TS `colX`).
pub fn col_x(g: &GraphGeometry, col: f64) -> f64 {
    g.pad_left + col * g.cw
}

/// The highest column, -1 without commits (TS `maxCol`).
pub fn max_col(commits: &[Commit]) -> i64 {
    commits.iter().map(|c| i64::from(c.col)).max().unwrap_or(-1)
}

/// The column after the last commit: where new commits and the working-changes node go
/// (TS `maxCol(commits) + 1`).
pub fn next_col(commits: &[Commit]) -> u32 {
    commits.iter().map(|c| c.col + 1).max().unwrap_or(0)
}

/// The newest commit of a lane (highest column), `None` for an empty lane (TS `headOf`).
pub fn head_of(commits: &[Commit], lane: usize) -> Option<&Commit> {
    let mut h: Option<&Commit> = None;
    for c in commits {
        if c.lane == lane && h.is_none_or(|h| c.col > h.col) {
            h = Some(c);
        }
    }
    h
}

/// The commits of a lane, oldest first (TS `laneCommits`).
pub fn lane_commits(commits: &[Commit], lane: usize) -> Vec<&Commit> {
    let mut out: Vec<&Commit> = commits.iter().filter(|c| c.lane == lane).collect();
    out.sort_by_key(|c| c.col);
    out
}

/// True for a merge commit (TS `isMerge`).
pub fn is_merge(c: &Commit) -> bool {
    c.parents.len() > 1
}

/// False for a real commit whose size is still loading (TS `churnKnown`). `loaded`, here and
/// in the size functions below, is the size loaded for it beside the history
/// ([`AppState::loaded_churn`](crate::AppState::loaded_churn)).
pub fn churn_known(c: &Commit, loaded: Option<Churn>) -> bool {
    c.churn.is_some() || loaded.is_some() || !is_object_id(&c.id)
}

/// The largest star, in pixels at 100 % zoom: about a third of a column, so neighbours never
/// touch (TS `MAX_STAR`).
pub const MAX_STAR: f64 = 32.0;

/// Star diameter in pixels (TS `nodeSize`). It grows with the logarithm of lines (or files)
/// changed, so a 10,000-line commit is noticeably bigger than a 10-line one without swallowing
/// its neighbours. Merges are small; real commits still loading get a neutral size.
#[expect(
    clippy::cast_precision_loss,
    reason = "line and file counts are far below 2^52"
)]
pub fn node_size(c: &Commit, loaded: Option<Churn>, size_by: SizeBy, zoom: f64) -> f64 {
    if is_merge(c) {
        return js_round(10.0 * zoom);
    }
    if size_by == SizeBy::Uniform {
        return js_round(16.0 * zoom);
    }
    if !churn_known(c, loaded) {
        return js_round(12.0 * zoom);
    }
    let ch = churn(c, loaded);
    let v = if size_by == SizeBy::Files {
        9.0 + 7.0 * (1.0 + ch.files as f64).log2()
    } else {
        9.0 + 5.5 * (1.0 + ch.add as f64 + ch.del as f64).log10()
    };
    js_round(v.clamp(9.0, MAX_STAR) * zoom)
}

/// The stellar class of a commit's size, used in labels and the detail panel (TS
/// `sizeClass`): `merge`, `supergiant`, `giant`, `main sequence` or `dwarf`; empty while the
/// size is loading.
pub fn size_class(c: &Commit, loaded: Option<Churn>) -> &'static str {
    if is_merge(c) {
        return "merge";
    }
    if !churn_known(c, loaded) {
        return "";
    }
    let ch = churn(c, loaded);
    let t = ch.add + ch.del;
    if t > 1000 {
        "supergiant"
    } else if t > 250 {
        "giant"
    } else if t > 60 {
        "main sequence"
    } else {
        "dwarf"
    }
}

/// `1234` → `1.2k`, `12345` → `12k` (TS `kfmt`, with JavaScript `toFixed` rounding).
#[expect(
    clippy::cast_precision_loss,
    reason = "TS number arithmetic; counts are far below 2^52"
)]
pub fn kfmt(n: u64) -> String {
    if n < 1000 {
        return n.to_string();
    }
    if n >= 10_000 {
        // `toFixed(0)` rounds an exact half up; n / 1000 is a half exactly when n % 1000 == 500.
        return format!("{}k", (n + 500) / 1000);
    }
    // n / 1000 is never exactly halfway between two tenths in binary, so Rust's exact decimal
    // rounding gives what `toFixed(1)` gives.
    let fixed = format!("{:.1}", n as f64 / 1000.0);
    let fixed = fixed.strip_suffix(".0").unwrap_or(&fixed);
    format!("{fixed}k")
}

/// `48213` → `48,213` (TS `toLocaleString('en-US')` of an integer).
pub fn fmt_thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// What a stop of a star's radial gradient is coloured with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StarStopColor {
    /// The `core` theme token (the white-hot centre).
    Core,
    /// The lane colour at this alpha (0 to 255).
    Lane(u8),
    /// Transparent.
    Transparent,
}

/// The radial gradient of a star, centre outwards: offset in percent and colour (TS
/// `starBackground`, a CSS `radial-gradient` of `--core` and the lane colour).
pub const STAR_GRADIENT: [(f32, StarStopColor); 5] = [
    (0.0, StarStopColor::Core),
    (24.0, StarStopColor::Lane(0xFF)),
    (42.0, StarStopColor::Lane(0xAA)),
    (60.0, StarStopColor::Lane(0x33)),
    (71.0, StarStopColor::Transparent),
];

/// The settings that decide which lanes the graph shows (TS `visibleLanes` options).
#[derive(Debug, Clone, Copy)]
pub struct LaneVisibility<'a> {
    /// Hidden lanes.
    pub hidden: &'a BTreeMap<usize, bool>,
    /// The solo lane.
    pub solo: Option<usize>,
    /// Focus HEAD: only the checked-out lane and `main` (lane 1).
    pub smart: bool,
    /// The checked-out lane.
    pub head: usize,
}

/// The lanes shown in the graph, in order (TS `visibleLanes`).
pub fn visible_lanes(lane_count: usize, opts: LaneVisibility<'_>) -> Vec<usize> {
    let all = 0..lane_count;
    if opts.smart {
        return all.filter(|i| *i == opts.head || *i == 1).collect();
    }
    if let Some(solo) = opts.solo {
        return all.filter(|i| *i == solo).collect();
    }
    all.filter(|i| opts.hidden.get(i) != Some(&true)).collect()
}

/// The ancestors and descendants of a commit, itself included (TS `lineage`).
pub fn lineage(commits: &[Commit], id: &str) -> HashSet<String> {
    let by_id: HashMap<&str, &Commit> = commits.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut out: HashSet<String> = HashSet::new();
    let mut stack: Vec<&str> = vec![id];
    while let Some(cur) = stack.pop() {
        if out.contains(cur) {
            continue;
        }
        out.insert(cur.to_owned());
        if let Some(c) = by_id.get(cur) {
            stack.extend(c.parents.iter().map(String::as_str));
        }
    }
    let mut kids: HashMap<&str, Vec<&str>> = HashMap::new();
    for c in commits {
        for p in &c.parents {
            kids.entry(p.as_str()).or_default().push(c.id.as_str());
        }
    }
    let mut down: Vec<&str> = vec![id];
    while let Some(cur) = down.pop() {
        for k in kids.get(cur).map(Vec::as_slice).unwrap_or_default() {
            if out.insert((*k).to_owned()) {
                down.push(k);
            }
        }
    }
    out
}

/// A point in graph pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// x.
    pub x: f64,
    /// y.
    pub y: f64,
}

/// One command of an edge path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCommand {
    /// Starts a path (`M`).
    MoveTo(Point),
    /// A straight line (`L`).
    LineTo(Point),
    /// A cubic Bézier curve with two control points (`C`).
    CubicTo(Point, Point, Point),
}

/// The path from a parent (`from`) to a child (`to`) (TS `edgePath`). Same lane: straight.
/// First parent on another lane: the child's lane curves out of the parent. Second (merged)
/// parent: curves into the child late.
pub fn edge_path(
    g: &GraphGeometry,
    from: Point,
    to: Point,
    first_parent: bool,
) -> Vec<PathCommand> {
    let Point { x: x1, y: y1 } = from;
    let Point { x: x2, y: y2 } = to;
    let cw = g.cw;
    let p = |x, y| Point { x, y };
    #[expect(clippy::float_cmp, reason = "TS compares lane ys exactly")]
    let same_lane = y1 == y2;
    if same_lane {
        return vec![PathCommand::MoveTo(from), PathCommand::LineTo(to)];
    }
    if first_parent {
        let m = x2.min(x1 + cw);
        return vec![
            PathCommand::MoveTo(from),
            PathCommand::CubicTo(p(x1 + cw * 0.6, y1), p(m - cw * 0.6, y2), p(m, y2)),
            PathCommand::LineTo(to),
        ];
    }
    let m = x1.max(x2 - cw);
    vec![
        PathCommand::MoveTo(from),
        PathCommand::LineTo(p(m, y1)),
        PathCommand::CubicTo(p(m + cw * 0.6, y1), p(x2 - cw * 0.6, y2), to),
    ]
}

/// A number as JavaScript prints it in a template string (integers without a fraction).
fn js_number(x: f64) -> String {
    if x == 0.0 {
        return "0".to_owned();
    }
    if x.fract() == 0.0 && x.abs() < 1e21 {
        return format!("{x:.0}");
    }
    format!("{x}")
}

/// The SVG path data of [`edge_path`], as TS returned it (`M0 10L96 10`).
pub fn path_to_svg(path: &[PathCommand]) -> String {
    let mut out = String::new();
    let pt = |q: &Point| format!("{} {}", js_number(q.x), js_number(q.y));
    for cmd in path {
        match cmd {
            PathCommand::MoveTo(q) => {
                let _ = write!(out, "M{}", pt(q));
            }
            PathCommand::LineTo(q) => {
                let _ = write!(out, "L{}", pt(q));
            }
            PathCommand::CubicTo(a, b, c) => {
                let _ = write!(out, "C{} {} {}", pt(a), pt(b), pt(c));
            }
        }
    }
    out
}

/// A tick of the month axis (TS `MonthTick`).
#[derive(Debug, Clone, PartialEq)]
pub struct MonthTick {
    /// x of the tick.
    pub x: f64,
    /// `Apr 2026`.
    pub label: String,
}

/// One tick at the first commit of each calendar month (TS `monthTicks`; months in UTC).
pub fn month_ticks(g: &GraphGeometry, commits: &[Commit]) -> Vec<MonthTick> {
    let mut sorted: Vec<&Commit> = commits.iter().collect();
    sorted.sort_by_key(|c| c.col);
    let mut ticks = Vec::new();
    let mut last: Option<(i64, usize)> = None;
    for c in sorted {
        let d = civil_utc(c.ts);
        let m = (d.year, d.month);
        if last != Some(m) {
            last = Some(m);
            ticks.push(MonthTick {
                x: col_x(g, f64::from(c.col)) - g.cw / 2.0,
                label: format!("{} {}", month_name(d.month), d.year),
            });
        }
    }
    ticks
}

/// The remote names (`origin`, `upstream`) whose tracking ref points at each commit (TS
/// `remoteMarkers`).
pub fn remote_markers(lanes: &[Lane]) -> BTreeMap<String, Vec<String>> {
    let mut at: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for l in lanes {
        if let Some(remote) = &l.remote {
            at.entry(remote.clone())
                .or_default()
                .push("origin".to_owned());
        }
        if let Some(upstream) = &l.upstream {
            at.entry(upstream.clone())
                .or_default()
                .push("upstream".to_owned());
        }
    }
    at
}

/// The ahead/behind summary under a lane name (TS `aheadBehindLabel`).
pub fn ahead_behind_label(l: &Lane) -> String {
    match l.kind {
        Some(LaneKind::Merged) => "merged, branch deleted".to_owned(),
        Some(LaneKind::Remote) => "remote only".to_owned(),
        Some(LaneKind::Detached) => "detached HEAD".to_owned(),
        _ if l.up.is_some() => format!("↑{} ↓{}", l.ahead, l.behind),
        _ => format!("local only · ↑{}", l.ahead),
    }
}

/// Commit search: a message substring, a SHA prefix or an author-name substring, ignoring
/// case; an empty query matches everything (TS `matchesSearch`).
pub fn matches_search(
    c: &Commit,
    query: &str,
    sha_of: impl Fn(&str) -> String,
    author_name: impl Fn(&str) -> String,
) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    c.msg.to_lowercase().contains(&q)
        || sha_of(&c.id).starts_with(&q)
        || author_name(&c.author).to_lowercase().contains(&q)
}

#[cfg(test)]
mod tests;
