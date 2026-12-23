//! The "Universe" commit graph: the port of `apps/desktop/src/model/graph.ts`.
//!
//! Time runs from top to bottom (one row per commit), one vertical lane per branch;
//! [`crate::history`] says where everything stands. These are the pure helpers: lane heads and
//! lane commits, star sizes, lane visibility, remote markers, labels and commit search.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::demo::{churn, is_object_id, js_round};
use crate::state::SizeBy;
use crate::types::{Churn, Commit, Lane, LaneKind};

/// Smallest zoom (TS `MIN_ZOOM`).
pub const MIN_ZOOM: f64 = 0.5;
/// Largest zoom (TS `MAX_ZOOM`).
pub const MAX_ZOOM: f64 = 3.0;
/// `z` within [`MIN_ZOOM`]..=[`MAX_ZOOM`] (TS `clampZoom`).
pub fn clamp_zoom(z: f64) -> f64 {
    z.clamp(MIN_ZOOM, MAX_ZOOM)
}

/// The newest commit's place in time, -1 without commits (TS `maxCol`).
pub fn max_seq(commits: &[Commit]) -> i64 {
    commits.iter().map(|c| i64::from(c.seq)).max().unwrap_or(-1)
}

/// The place in time of a new commit, after every other (TS `maxCol(commits) + 1`).
pub fn next_seq(commits: &[Commit]) -> u32 {
    commits.iter().map(|c| c.seq + 1).max().unwrap_or(0)
}

/// The newest commit of a lane, `None` for an empty lane (TS `headOf`).
pub fn head_of(commits: &[Commit], lane: usize) -> Option<&Commit> {
    let mut h: Option<&Commit> = None;
    for c in commits {
        if c.lane == lane && h.is_none_or(|h| c.seq > h.seq) {
            h = Some(c);
        }
    }
    h
}

/// The commits of a lane, oldest first (TS `laneCommits`).
pub fn lane_commits(commits: &[Commit], lane: usize) -> Vec<&Commit> {
    let mut out: Vec<&Commit> = commits.iter().filter(|c| c.lane == lane).collect();
    out.sort_by_key(|c| c.seq);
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

/// The smallest star, as a share of the largest.
const MIN_STAR_SHARE: f64 = 0.4;

/// Star diameter in pixels (TS `nodeSize`), at most `max`
/// ([`HistoryLayout::star`](crate::history::geometry::HistoryLayout::star)). It grows
/// with the logarithm of lines (or files) changed, so a 10,000-line commit is noticeably bigger
/// than a 10-line one without covering the rows above and below it. Merges are the smallest;
/// real commits still loading get a neutral size.
#[expect(
    clippy::cast_precision_loss,
    reason = "line and file counts are far below 2^52"
)]
pub fn node_size(c: &Commit, loaded: Option<Churn>, size_by: SizeBy, max: f64) -> f64 {
    // Where the commit stands between the smallest star (0) and the largest (1).
    let weight = if is_merge(c) {
        0.0
    } else if size_by == SizeBy::Uniform {
        0.3
    } else if !churn_known(c, loaded) {
        0.15
    } else {
        let ch = churn(c, loaded);
        if size_by == SizeBy::Files {
            // About ten files make the largest star.
            (1.0 + ch.files as f64).log2() / 3.3
        } else {
            // About 15,000 lines do.
            (1.0 + ch.add as f64 + ch.del as f64).log10() / 4.2
        }
    };
    js_round(max * (MIN_STAR_SHARE + (1.0 - MIN_STAR_SHARE) * weight.min(1.0)))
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
    /// The lanes.
    pub lanes: &'a [Lane],
    /// Hidden lanes.
    pub hidden: &'a BTreeMap<usize, bool>,
    /// The solo lane.
    pub solo: Option<usize>,
    /// Focus HEAD: HEAD's lane and the trunk lane ([`trunk_lane`]).
    pub focus_head: bool,
    /// The checked-out lane.
    pub head: usize,
}

/// The graph header's Focus HEAD button: its text, which is also its accessible name.
pub const FOCUS_HEAD_LABEL: &str = "Focus HEAD";

/// The tooltip of the Focus HEAD button.
pub const FOCUS_HEAD_TITLE: &str = "Show only HEAD, its target and upstream";

/// The names of a project's main line, tried in this order by [`trunk_lane`].
const PRIMARY_BRANCHES: [&str; 5] = ["main", "master", "trunk", "develop", "dev"];

/// Whether lane `l` is a main-line branch: its name is `main`, `master`, `trunk`, `develop` or
/// `dev`, for a remote-only lane after the remote's name (`origin/main`). A local `feature/main`
/// is not, nor a lane that branches share.
pub fn is_main_line(l: &Lane) -> bool {
    let name = match (l.kind, l.name.split_once('/')) {
        (Some(LaneKind::Merged | LaneKind::Overflow), _) => return false,
        (Some(LaneKind::Remote), Some((_, branch))) => branch,
        _ => l.name.as_str(),
    };
    PRIMARY_BRANCHES.contains(&name)
}

/// The trunk lane Focus HEAD keeps beside HEAD's: the first lane other than `head` named
/// `main`, `master`, `trunk`, `develop` or `dev` (a remote-only lane after `<remote>/`); in the demo
/// (lanes without a kind) lane 1, its `main`; else none.
pub fn trunk_lane(lanes: &[Lane], head: usize) -> Option<usize> {
    let found = lanes
        .iter()
        .enumerate()
        .find(|(i, l)| *i != head && is_main_line(l));
    if let Some((i, _)) = found {
        return Some(i);
    }
    let demo = !lanes.is_empty() && lanes.iter().all(|l| l.kind.is_none());
    (demo && head != 1 && lanes.len() > 1).then_some(1)
}

/// The lanes shown in the graph, in order (TS `visibleLanes`; Focus HEAD keeps HEAD's lane and
/// [`trunk_lane`] instead of TS's lane 1).
pub fn visible_lanes(opts: LaneVisibility<'_>) -> Vec<usize> {
    let all = 0..opts.lanes.len();
    if opts.focus_head {
        let trunk = trunk_lane(opts.lanes, opts.head);
        return all
            .filter(|i| *i == opts.head || Some(*i) == trunk)
            .collect();
    }
    if let Some(solo) = opts.solo {
        return all.filter(|i| *i == solo).collect();
    }
    all.filter(|i| opts.hidden.get(i) != Some(&true)).collect()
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

/// Whether several branches share the lane (merged work, "more branches").
fn is_shared(l: &Lane) -> bool {
    matches!(l.kind, Some(LaneKind::Merged | LaneKind::Overflow)) && l.names.len() > 1
}

/// What a branch's pill says after its name: `↑2 ↓1`, `local ↑6`, `remote`, a note. Its tooltip
/// has the words in full. Empty when the branch is even with its upstream, and where several
/// branches share a lane, whose note is about all of them.
pub fn branch_state(l: &Lane) -> String {
    if is_shared(l) || l.kind == Some(LaneKind::Overflow) {
        return String::new();
    }
    if let Some(note) = &l.note {
        return note.clone();
    }
    let mut parts = Vec::new();
    match l.kind {
        Some(LaneKind::Merged) => return "merged".to_owned(),
        Some(LaneKind::Remote) => return "remote".to_owned(),
        Some(LaneKind::Detached) => return "detached".to_owned(),
        _ if l.up.is_none() => parts.push("local".to_owned()),
        _ => {}
    }
    if l.ahead > 0 {
        parts.push(format!("↑{}", l.ahead));
    }
    if l.behind > 0 {
        parts.push(format!("↓{}", l.behind));
    }
    parts.join(" ")
}

/// How a branch stands, in words: `2 ahead, 1 behind`, `even with its upstream`, `remote only`,
/// or its note.
fn state_words(l: &Lane) -> String {
    let counted = l.note.is_none() && matches!(l.kind, Some(LaneKind::Local) | None);
    if !counted {
        return match (&l.note, l.kind) {
            (Some(note), _) => note.clone(),
            (None, Some(LaneKind::Remote)) => "remote only".to_owned(),
            _ => branch_state(l),
        };
    }
    let mut parts = Vec::new();
    if l.up.is_none() {
        parts.push("local only".to_owned());
    }
    if l.ahead > 0 {
        parts.push(format!("{} ahead", l.ahead));
    }
    if l.behind > 0 {
        parts.push(format!("{} behind", l.behind));
    }
    if parts.is_empty() {
        parts.push("even with its upstream".to_owned());
    }
    parts.join(", ")
}

/// Whether the checks of pull request `number` pass. Only the demo has pull requests on its
/// lanes.
pub fn checks_pass(number: u32) -> bool {
    number != 42
}

/// `checks passing` or `checks failing`.
pub fn checks_label(number: u32) -> &'static str {
    if checks_pass(number) {
        "checks passing"
    } else {
        "checks failing"
    }
}

/// Everything about branch `name` of lane `l` in one line, its accessible name: `feature/x,
/// HEAD, 2 ahead, 1 behind, pull request 42, checks failing`.
pub fn branch_a11y(name: &str, l: &Lane, is_head: bool) -> String {
    let mut out = name.to_owned();
    if is_head {
        out.push_str(", HEAD");
    }
    let state = state_words(l);
    if !state.is_empty() {
        let _ = write!(out, ", {state}");
    }
    if let Some(pr) = l.pr {
        let _ = write!(out, ", pull request {pr}, {}", checks_label(pr));
    }
    out
}

/// The first hint of [`branch_tooltip`]. A branch that another worktree has can't be checked out,
/// so its pill leaves it out.
pub const CHECKOUT_HINT: &str = "Double-click: checkout · ";

/// A branch pill's tooltip: [`branch_a11y`], then what the mouse can do with it. Merged work
/// and branches without a lane can't be checked out or dragged.
pub fn branch_tooltip(name: &str, l: &Lane, is_head: bool) -> String {
    let one_branch = !matches!(l.kind, Some(LaneKind::Merged | LaneKind::Overflow));
    let (checkout, drag) = if one_branch {
        (
            CHECKOUT_HINT,
            "Drag onto another branch: merge or rebase · ",
        )
    } else {
        ("", "")
    };
    format!(
        "{}\n{checkout}{drag}Right-click: more",
        branch_a11y(name, l, is_head)
    )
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
