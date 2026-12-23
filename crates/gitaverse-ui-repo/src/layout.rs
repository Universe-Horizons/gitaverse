//! The "Universe" view of a repository, built from the core's DTOs: one horizontal lane per
//! branch, commits placed in time order, working-copy files and stashes. Pure, no I/O. Port of
//! `apps/desktop/electron/repo/layout.ts`.
//!
//! Rust additions: branches past the lane budget share up to [`MAX_OVERFLOW_LANES`] lanes named
//! after them (never folded); merged branches and history no branch reaches are folded into
//! their merge commits or, with "Show merged work" on, packed into lanes named after where the
//! history came from ([`gitaverse_ui_model::fold`]).

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use gitaverse_api::{CommitSummaryDto, OperationStateDto, RefDto, RefsViewDto, StatusDto};
use gitaverse_domain::{HeadKind, StatusCode};
use gitaverse_ui_model::fold::{
    ChainHints, MERGED_LANE_COLOR, fold_merged, name_merged_lanes, stash_branch,
};
use gitaverse_ui_model::graph::is_main_line;
use gitaverse_ui_model::{
    Author, BranchRef, Commit, FileStatus, HeadState, JournalEntry, Lane, LaneKind, LocalBranch,
    OperationKind, RemoteBranches, RepoOperation, RepoSnapshot, StageState, Stash, WipFile,
};

use crate::service::DEFAULT_LIMIT;

/// Lane colours (from the design), used in order (TS `LANE_COLORS`).
pub const LANE_COLORS: [&str; 12] = [
    "#56B4E9", "#2BB589", "#E8743B", "#CC79A7", "#7FA7FF", "#E69F00", "#B9A6FF", "#6FD3C1",
    "#F29CB5", "#F6B48C", "#8FB8FF", "#C9D86B",
];
const AUTHOR_COLORS: [&str; 7] = [
    "#B9A6FF", "#6FD3C1", "#F6B48C", "#8FB8FF", "#F29CB5", "#C9D86B", "#F2B84B",
];

/// Most lanes local branches may take; the rest show as pills on their tip.
pub const MAX_LOCAL_LANES: usize = 48;
/// Most lanes remote-only branches may take.
pub const MAX_REMOTE_LANES: usize = 24;
/// Most lanes of merged branches and history no branch reaches while "Show merged work" is on;
/// otherwise only what no merge commit reaches (a tag or a stash keeps it) takes them.
pub const MAX_MERGED_LANES: usize = 4;
/// Most lanes the branches beyond the lane budget share ("more branches" lanes, named after
/// them). They are live branches: never folded, merged or not.
pub const MAX_OVERFLOW_LANES: usize = 4;

const PRIMARY: [&str; 5] = ["main", "master", "trunk", "develop", "dev"];

/// What [`build_snapshot`] lays out (TS `LayoutInput`).
#[derive(Debug, Clone)]
pub struct LayoutInput<'a> {
    /// The core's session id.
    pub repo_id: &'a str,
    /// The repository root.
    pub path: &'a str,
    /// Newest first, as `git log --date-order` returns them.
    pub commits: &'a [CommitSummaryDto],
    /// Whether `commits` is the whole history.
    pub complete: bool,
    /// Refs, HEAD and stashes.
    pub refs: &'a RefsViewDto,
    /// The working copy.
    pub status: &'a StatusDto,
    /// The undo journal, newest last.
    pub journal: Vec<JournalEntry>,
    /// "Show merged work": merged branches keep lanes of their own (named after them) instead
    /// of being folded into their merge commits (Rust addition,
    /// [`gitaverse_ui_model::fold`]).
    pub show_merged: bool,
}

/// The colour a branch has by its name: trunk colours are fixed, others hashed (TS `laneColor`).
pub fn lane_color(name: &str) -> &'static str {
    // `origin/main` is coloured as `main` (TS `/^[^/]+\/(?=(main|master|trunk|develop|dev)$)/`).
    let short = match name.split_once('/') {
        Some((first, rest)) if !first.is_empty() && PRIMARY.contains(&rest) => rest,
        _ => name,
    };
    match short {
        "main" | "master" | "trunk" => LANE_COLORS[0],
        "develop" | "dev" => LANE_COLORS[1],
        _ => {
            let n = u32::try_from(LANE_COLORS.len() - 2).unwrap_or(1);
            LANE_COLORS
                .get(2 + hash(name).rem_euclid(n) as usize)
                .copied()
                .unwrap_or(LANE_COLORS[2])
        }
    }
}

/// Two colours this near are hard to tell apart as thin lines: the blues, the pinks.
const ALIKE: i32 = 62;

/// Whether the lane colours `a` and `b` look the same as thin lines.
fn alike(a: &str, b: &str) -> bool {
    let rgb = |hex: &str| {
        let part = |at: usize| {
            hex.get(at..at + 2)
                .and_then(|x| i32::from_str_radix(x, 16).ok())
        };
        [1, 3, 5].map(|at| part(at).unwrap_or(0))
    };
    let far: i32 = rgb(a)
        .iter()
        .zip(rgb(b))
        .map(|(x, y)| (x - y) * (x - y))
        .sum();
    far <= ALIKE * ALIKE
}

/// Gives a branch another colour when one of the two beside it in the graph looks like it. The
/// lines stand by the age of their newest commit; whatever is checked out does not count, so that
/// checking out changes no colour. The trunk keeps its colours.
fn tell_apart(lanes: &mut [Lane], commits: &[Commit]) {
    let mut newest: Vec<Option<u32>> = vec![None; lanes.len()];
    for c in commits {
        if let Some(seq) = newest.get_mut(c.lane) {
            *seq = (*seq).max(Some(c.seq));
        }
    }
    let mut order: Vec<usize> = (0..lanes.len())
        .filter(|&i| {
            matches!(
                lanes[i].kind,
                Some(LaneKind::Local | LaneKind::Remote | LaneKind::Detached)
            )
        })
        .collect();
    order.sort_by_key(|&i| (!is_main_line(&lanes[i]), std::cmp::Reverse(newest[i])));
    for k in 0..order.len() {
        let lane = &lanes[order[k]];
        if is_main_line(lane) {
            continue;
        }
        let beside: Vec<&str> = order[k.saturating_sub(2)..k]
            .iter()
            .map(|&i| lanes[i].color.as_str())
            .collect();
        let free = |color: &str| !beside.iter().any(|b| alike(color, b));
        if free(&lane.color) {
            continue;
        }
        let own = LANE_COLORS.iter().position(|c| *c == lane.color);
        let after = own.map_or(0, |i| i + 1);
        // The first two are the trunk's.
        let next = (0..LANE_COLORS.len())
            .map(|i| (after + i) % LANE_COLORS.len())
            .filter(|&i| i >= 2)
            .find_map(|i| LANE_COLORS.get(i).filter(|c| free(c)));
        if let Some(color) = next {
            (*color).clone_into(&mut lanes[order[k]].color);
        }
    }
}

/// FNV-1a over UTF-16 code units (TS `hash`, which read `charCodeAt`).
fn hash(s: &str) -> u32 {
    s.encode_utf16().fold(2_166_136_261_u32, |h, unit| {
        (h ^ u32::from(unit)).wrapping_mul(16_777_619)
    })
}

/// `"Ana Ruiz"` → `"AR"`; `"kenji"` → `"KE"`; `""` → `"?"` (TS `initialsOf`).
pub fn initials_of(name: &str) -> String {
    let parts: Vec<&str> = name
        .trim()
        .split(|c: char| c.is_whitespace() || matches!(c, '.' | '_' | '-'))
        .filter(|p| !p.is_empty())
        .collect();
    match parts.as_slice() {
        [first, .., last] => first
            .chars()
            .take(1)
            .chain(last.chars().take(1))
            .collect::<String>()
            .to_uppercase(),
        [only] => only.chars().take(2).collect::<String>().to_uppercase(),
        [] => "?".to_owned(),
    }
}

/// Author key: the lower-cased e-mail, stable across name spellings (TS `authorKey`).
pub fn author_key(email: &str, name: &str) -> String {
    if email.is_empty() { name } else { email }.to_lowercase()
}

/// The author record of the view model (TS `makeAuthor`).
pub fn make_author(name: &str, email: &str) -> Author {
    let shown = if name.is_empty() { email } else { name };
    let n = u32::try_from(AUTHOR_COLORS.len()).unwrap_or(1);
    Author {
        name: shown.to_owned(),
        color: AUTHOR_COLORS
            .get(hash(&email.to_lowercase()).rem_euclid(n) as usize)
            .copied()
            .unwrap_or(AUTHOR_COLORS[0])
            .to_owned(),
        initials: Some(initials_of(shown)),
    }
}

/// `refs/heads/feature/x` → `feature/x`; `refs/remotes/origin/main` → `origin/main` (TS
/// `shortRef`).
pub fn short_ref(name: &str) -> &str {
    ["refs/heads/", "refs/remotes/", "refs/tags/"]
        .iter()
        .find_map(|p| name.strip_prefix(p))
        .unwrap_or(name)
}

fn target_of(r: &RefDto) -> &str {
    r.peeled.as_deref().unwrap_or(&r.oid)
}

/// Status letter shown on the file badge (TS `badge`).
fn badge(code: StatusCode) -> FileStatus {
    match code {
        StatusCode::Added | StatusCode::Untracked => FileStatus::Added,
        StatusCode::Deleted => FileStatus::Deleted,
        StatusCode::Renamed => FileStatus::Renamed,
        StatusCode::Unmerged => FileStatus::Copied,
        _ => FileStatus::Modified,
    }
}

fn is_conflicted(e: &gitaverse_api::StatusEntryDto) -> bool {
    e.conflict.is_some() || e.index == StatusCode::Unmerged || e.worktree == StatusCode::Unmerged
}

/// Working-copy files: staged, unstaged or both (partial). Ignored files are skipped (TS
/// `wipFiles`).
pub fn wip_files(status: &StatusDto) -> Vec<WipFile> {
    let mut out = Vec::new();
    for e in &status.entries {
        if e.index == StatusCode::Ignored || e.worktree == StatusCode::Ignored {
            continue;
        }
        if is_conflicted(e) {
            out.push(WipFile {
                p: e.path.clone(),
                s: FileStatus::Copied,
                st: StageState::Unstaged,
            });
            continue;
        }
        let untracked = e.index == StatusCode::Untracked || e.worktree == StatusCode::Untracked;
        let staged = !untracked && e.index != StatusCode::Unmodified;
        let unstaged = untracked || e.worktree != StatusCode::Unmodified;
        let st = match (staged, unstaged) {
            (true, true) => StageState::Partial,
            (true, false) => StageState::Staged,
            _ => StageState::Unstaged,
        };
        let code = if !unstaged {
            e.index
        } else if untracked {
            StatusCode::Untracked
        } else {
            e.worktree
        };
        out.push(WipFile {
            p: e.path.clone(),
            s: badge(code),
            st,
        });
    }
    out
}

/// Paths with unresolved conflicts (TS `conflictedPaths`).
pub fn conflicted_paths(status: &StatusDto) -> Vec<String> {
    status
        .entries
        .iter()
        .filter(|e| is_conflicted(e))
        .map(|e| e.path.clone())
        .collect()
}

/// The operation in progress (TS `operationOf`).
pub fn operation_of(status: &StatusDto) -> RepoOperation {
    let kind = |kind| RepoOperation {
        kind,
        current: None,
        total: None,
        onto: None,
    };
    match &status.operation {
        OperationStateDto::Rebase {
            onto,
            current,
            total,
            ..
        } => RepoOperation {
            kind: OperationKind::Rebase,
            current: *current,
            total: *total,
            onto: onto.clone(),
        },
        OperationStateDto::None => kind(OperationKind::None),
        OperationStateDto::Merge { .. } => kind(OperationKind::Merge),
        OperationStateDto::CherryPick { .. } => kind(OperationKind::CherryPick),
        OperationStateDto::Revert { .. } => kind(OperationKind::Revert),
        OperationStateDto::Bisect => kind(OperationKind::Bisect),
    }
}

/// A branch that may get a lane (TS `LaneSeed`).
struct LaneSeed<'a> {
    name: String,
    ref_name: Option<&'a str>,
    kind: LaneKind,
    tip: &'a str,
    upstream_ref: Option<&'a str>,
    ahead: u32,
    behind: u32,
    up: Option<String>,
}

fn primary_rank(name: &str) -> usize {
    PRIMARY
        .iter()
        .position(|p| *p == name)
        .unwrap_or(PRIMARY.len())
}

/// An approximation of JavaScript's `a.localeCompare(b)` (ICU root collation) for branch names:
/// case-insensitive first, then lower case before upper case.
fn locale_compare(a: &str, b: &str) -> Ordering {
    let primary = a.to_lowercase().cmp(&b.to_lowercase());
    if primary != Ordering::Equal {
        return primary;
    }
    for (x, y) in a.chars().zip(b.chars()) {
        if x != y {
            return match (x.is_lowercase(), y.is_lowercase()) {
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                _ => x.cmp(&y),
            };
        }
    }
    a.len().cmp(&b.len())
}

/// The last non-empty segment of a path (TS `path.split(/[\\/]/).filter(Boolean).pop()`).
pub(crate) fn base_name(path: &str) -> &str {
    path.split(['/', '\\'])
        .rfind(|s| !s.is_empty())
        .unwrap_or(path)
}

fn lane(name: String, color: &str, kind: LaneKind, ref_name: Option<String>) -> Lane {
    Lane {
        name,
        color: color.to_owned(),
        kind: Some(kind),
        ref_name,
        ..Lane::default()
    }
}

/// Builds the snapshot (TS `buildSnapshot`). Commits with a parent outside the loaded window keep
/// that parent id.
pub fn build_snapshot(input: LayoutInput<'_>) -> RepoSnapshot {
    let LayoutInput {
        repo_id,
        path,
        commits: all_commits,
        complete,
        refs,
        status,
        journal,
        show_merged,
    } = input;
    // `git log --all` also walks refs/stash: a stash's own commits (and its index and untracked
    // commits) are not history; stashes show as markers on their base commit instead.
    let stash_oids: HashSet<&str> = refs
        .stashes
        .iter()
        .flat_map(|s| {
            [
                Some(s.oid.as_str()),
                Some(s.index_oid.as_str()),
                s.untracked_oid.as_deref(),
            ]
        })
        .flatten()
        .collect();
    let summaries: Vec<&CommitSummaryDto> = all_commits
        .iter()
        .filter(|c| !stash_oids.contains(c.oid.as_str()))
        .collect();
    let by_id: HashMap<&str, &CommitSummaryDto> =
        summaries.iter().map(|c| (c.oid.as_str(), *c)).collect();
    // Oldest first: date order lists children before parents, so reversing gives a valid timeline.
    let ordered: Vec<&CommitSummaryDto> = summaries.iter().rev().copied().collect();
    let seq_of: HashMap<&str, usize> = ordered
        .iter()
        .enumerate()
        .map(|(i, c)| (c.oid.as_str(), i))
        .collect();
    let seq = |oid: &str| seq_of.get(oid).copied().unwrap_or(0);
    let tip_time = |oid: &str| by_id.get(oid).map_or(0, |c| c.author.time);
    let first_parent = |oid: &str| {
        by_id
            .get(oid)
            .and_then(|c| c.parents.first())
            .map(String::as_str)
    };

    // ---- lane seeds: HEAD (or detached), primary branches, other local, remote-only
    // An unborn branch (no commits yet) still has a name.
    let head_ref: Option<&str> = if refs.head.kind == HeadKind::Detached {
        None
    } else {
        refs.head.ref_name.as_deref()
    };
    let mut local_seeds: Vec<LaneSeed<'_>> = refs
        .local
        .iter()
        .map(|r| LaneSeed {
            name: short_ref(&r.name).to_owned(),
            ref_name: Some(r.name.as_str()),
            kind: LaneKind::Local,
            tip: target_of(r),
            upstream_ref: r.upstream.as_deref(),
            ahead: r.track.as_ref().map_or(0, |t| t.ahead),
            behind: r.track.as_ref().map_or(0, |t| t.behind),
            up: r.upstream.as_deref().map(|u| short_ref(u).to_owned()),
        })
        .collect();
    // Primary branches claim first, so the trunk keeps its history whatever is checked out;
    // then the checked-out branch, then the rest by recency.
    local_seeds.sort_by(|a, b| {
        primary_rank(&a.name)
            .cmp(&primary_rank(&b.name))
            .then_with(|| {
                let ha = usize::from(a.ref_name.is_none() || a.ref_name != head_ref);
                let hb = usize::from(b.ref_name.is_none() || b.ref_name != head_ref);
                ha.cmp(&hb)
            })
            .then_with(|| tip_time(b.tip).cmp(&tip_time(a.tip)))
    });
    let tracked: HashSet<&str> = local_seeds.iter().filter_map(|s| s.upstream_ref).collect();
    let remote_refs: Vec<&RefDto> = refs.remotes.iter().flat_map(|g| &g.refs).collect();
    let mut remote_seeds: Vec<LaneSeed<'_>> = remote_refs
        .iter()
        .filter(|r| !r.name.ends_with("/HEAD") && !tracked.contains(r.name.as_str()))
        .map(|r| LaneSeed {
            name: short_ref(&r.name).to_owned(),
            ref_name: Some(r.name.as_str()),
            kind: LaneKind::Remote,
            tip: target_of(r),
            upstream_ref: None,
            ahead: 0,
            behind: 0,
            up: None,
        })
        .collect();
    remote_seeds.sort_by_key(|s| std::cmp::Reverse(tip_time(s.tip)));

    let (primaries, others): (Vec<_>, Vec<_>) = local_seeds
        .into_iter()
        .partition(|s| primary_rank(&s.name) < PRIMARY.len());
    let mut seeds = primaries;
    if let (HeadKind::Detached, Some(oid)) = (refs.head.kind, refs.head.oid.as_deref()) {
        seeds.push(LaneSeed {
            name: format!("HEAD ({})", prefix(oid, 7)),
            ref_name: None,
            kind: LaneKind::Detached,
            tip: oid,
            upstream_ref: None,
            ahead: 0,
            behind: 0,
            up: None,
        });
    }
    seeds.extend(others);
    seeds.extend(remote_seeds);

    // ---- claim first-parent chains
    // Lane of each commit; -1 marks a provisional claim of a merged chain.
    let mut lane_of: HashMap<&str, i64> = HashMap::new();
    let mut lanes: Vec<Lane> = Vec::new();
    let mut pills: Vec<BranchRef> = Vec::new();
    // Branches beyond the budget whose tip no lane claims: name, kind, tip.
    let mut overflow: Vec<(String, LaneKind, &str)> = Vec::new();
    let mut local_count = 0;
    let mut remote_count = 0;
    for seed in seeds {
        let is_head_lane = seed.kind == LaneKind::Detached
            || (seed.ref_name.is_some() && seed.ref_name == head_ref);
        let budget_left = if seed.kind == LaneKind::Remote {
            remote_count < MAX_REMOTE_LANES
        } else {
            local_count < MAX_LOCAL_LANES
        };
        let owns_tip = by_id.contains_key(seed.tip) && !lane_of.contains_key(seed.tip);
        if !is_head_lane && (!budget_left || !owns_tip) {
            if by_id.contains_key(seed.tip) {
                // Past the budget, its history goes to a shared lane below (its tip keeps the
                // pill).
                if !budget_left && owns_tip {
                    overflow.push((seed.name.clone(), seed.kind, seed.tip));
                }
                pills.push(BranchRef {
                    name: seed.name,
                    at: seed.tip.to_owned(),
                });
            }
            continue;
        }
        let index = i64::try_from(lanes.len()).unwrap_or(i64::MAX);
        // Claim the first-parent chain from the tip.
        let mut cur = by_id.get_key_value(seed.tip).map(|(k, _)| *k);
        while let Some(oid) = cur {
            if lane_of.contains_key(oid) {
                break;
            }
            lane_of.insert(oid, index);
            cur = first_parent(oid).and_then(|p| by_id.get_key_value(p).map(|(k, _)| *k));
        }
        if seed.kind == LaneKind::Remote {
            remote_count += 1;
        } else {
            local_count += 1;
        }
        let remote_oid = seed
            .upstream_ref
            .and_then(|u| remote_refs.iter().find(|r| r.name == u))
            .map(|r| target_of(r));
        let branch = match (seed.kind, seed.name.split_once('/')) {
            (LaneKind::Remote, Some((_, branch))) => branch,
            _ => seed.name.as_str(),
        };
        // Only asked for the main lines, the lanes it matters for.
        let past_first_page = primary_rank(branch) < PRIMARY.len()
            && !all_commits
                .iter()
                .take(DEFAULT_LIMIT)
                .any(|c| c.oid == seed.tip);
        lanes.push(Lane {
            past_first_page,
            up: seed.up,
            remote: remote_oid
                .filter(|o| by_id.contains_key(o))
                .map(str::to_owned),
            ahead: seed.ahead,
            behind: seed.behind,
            ..lane(
                seed.name.clone(),
                lane_color(&seed.name),
                seed.kind,
                seed.ref_name.map(str::to_owned),
            )
        });
    }
    // The checked-out branch always has a lane (it carries the working-changes node).
    let found = lanes.iter().position(|l| {
        l.kind == Some(LaneKind::Detached)
            || (head_ref.is_some() && l.ref_name.as_deref() == head_ref)
    });
    let head = found.unwrap_or_else(|| {
        let name = head_ref.map_or("HEAD", short_ref).to_owned();
        let color = lane_color(&name);
        lanes.push(lane(
            name,
            color,
            LaneKind::Local,
            head_ref.map(str::to_owned),
        ));
        lanes.len() - 1
    });

    let mut children: HashMap<&str, i64> = HashMap::new();
    for c in &ordered {
        let at = to_i64(seq(&c.oid));
        for p in &c.parents {
            let e = children.entry(p.as_str()).or_insert(-1);
            *e = (*e).max(at);
        }
    }

    // ---- branches beyond the budget: their first-parent chains share "more branches" lanes,
    // named after them; claimed before merged history so they are never folded
    let mut over_chains: Vec<OverflowChain<'_>> = Vec::new();
    let mut over_of: HashMap<&str, usize> = HashMap::new();
    for (name, kind, tip) in overflow {
        if let Some(&k) = over_of.get(tip) {
            // An earlier branch of the budget's overflow took this tip: they share its chain.
            over_chains[k].names.push((name, kind));
            continue;
        }
        if lane_of.contains_key(tip) {
            continue;
        }
        let k = over_chains.len();
        let mut members: Vec<&str> = Vec::new();
        let mut start = to_i64(seq(tip));
        let mut cur = by_id.get_key_value(tip).map(|(key, _)| *key);
        while let Some(oid) = cur {
            if lane_of.contains_key(oid) {
                break;
            }
            lane_of.insert(oid, -2);
            over_of.insert(oid, k);
            members.push(oid);
            start = start.min(to_i64(seq(oid)));
            cur = first_parent(oid).and_then(|p| by_id.get_key_value(p).map(|(key, _)| *key));
        }
        let end = to_i64(seq(tip)).max(children.get(tip).copied().unwrap_or(-1));
        over_chains.push(OverflowChain {
            members,
            start,
            end,
            names: vec![(name, kind)],
        });
    }
    if !over_chains.is_empty() {
        over_chains.sort_by_key(|ch| ch.start);
        let extents: Vec<(i64, i64)> = over_chains.iter().map(|ch| (ch.start, ch.end)).collect();
        let (slots, count) = pack_lanes(&extents, MAX_OVERFLOW_LANES);
        let first_lane = lanes.len();
        let mut slot_names: Vec<Vec<(String, LaneKind)>> = vec![Vec::new(); count];
        for (ch, &slot) in over_chains.iter().zip(&slots) {
            slot_names[slot].extend(ch.names.iter().cloned());
            let target = to_i64(first_lane + slot);
            for m in &ch.members {
                lane_of.insert(m, target);
            }
        }
        for names in slot_names {
            lanes.push(overflow_lane(&names));
        }
    }

    // ---- commits no branch reaches by first parents (merged branches and history no branch
    // reaches): packed lanes, folded into their merge commits below unless "Show merged work"
    // is on
    let mut chains: Vec<Chain<'_>> = Vec::new();
    for c in &summaries {
        if lane_of.contains_key(c.oid.as_str()) {
            continue;
        }
        // Walk this chain without claiming yet, to know its extent.
        let mut start = to_i64(seq(&c.oid));
        let mut members: Vec<&str> = Vec::new();
        let mut cur = Some(c.oid.as_str());
        while let Some(oid) = cur {
            let Some((key, _)) = by_id.get_key_value(oid) else {
                break;
            };
            if lane_of.contains_key(oid) || members.contains(key) {
                break;
            }
            members.push(key);
            start = start.min(to_i64(seq(oid)));
            cur = first_parent(oid);
        }
        for m in members {
            lane_of.insert(m, -1);
        }
        let end = to_i64(seq(&c.oid)).max(children.get(c.oid.as_str()).copied().unwrap_or(-1));
        chains.push(Chain {
            tip: c.oid.as_str(),
            start,
            end,
        });
    }
    if !chains.is_empty() {
        chains.sort_by_key(|ch| ch.start);
        let extents: Vec<(i64, i64)> = chains.iter().map(|ch| (ch.start, ch.end)).collect();
        let (slots, count) = pack_lanes(&extents, MAX_MERGED_LANES);
        let first_lane = lanes.len();
        for _ in 0..count {
            // Named after where its history came from once the commits are placed
            // (`name_merged_lanes`).
            lanes.push(lane(
                String::new(),
                MERGED_LANE_COLOR,
                LaneKind::Merged,
                None,
            ));
        }
        for (ch, &slot) in chains.iter().zip(&slots) {
            // Claim for real now: reset the provisional marks of this chain.
            let target = to_i64(first_lane + slot);
            let mut cur = Some(ch.tip);
            while let Some(oid) = cur {
                match lane_of.get_mut(oid) {
                    Some(l) if *l == -1 => *l = target,
                    _ => break,
                }
                cur = first_parent(oid);
            }
        }
    }

    // ---- display order: primary branches first, HEAD next, then the rest, remote-only
    // branches, lanes of branches without a lane; merged lanes last
    let class = |l: &Lane| match l.kind {
        Some(LaneKind::Merged) => 4,
        Some(LaneKind::Overflow) => 3,
        Some(LaneKind::Remote) => 2,
        _ => 1,
    };
    let mut order: Vec<usize> = (0..lanes.len()).collect();
    order.sort_by(|&a, &b| {
        let (la, lb) = (&lanes[a], &lanes[b]);
        class(la)
            .cmp(&class(lb))
            .then_with(|| primary_rank(&la.name).cmp(&primary_rank(&lb.name)))
            .then_with(|| match (a == head, b == head) {
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                _ => a.cmp(&b),
            })
    });
    let mut remap = vec![0; lanes.len()];
    for (k, &i) in order.iter().enumerate() {
        remap[i] = k;
    }
    let sorted_lanes: Vec<Lane> = order.iter().map(|&i| lanes[i].clone()).collect();

    // ---- authors, tags, commits
    let mut authors: BTreeMap<String, Author> = BTreeMap::new();
    let mut tags_at: HashMap<&str, Vec<String>> = HashMap::new();
    let mut tags: Vec<BranchRef> = Vec::new();
    for t in &refs.tags {
        let at = target_of(t);
        let name = short_ref(&t.name).to_owned();
        tags_at.entry(at).or_default().push(name.clone());
        tags.push(BranchRef {
            name,
            at: at.to_owned(),
        });
    }
    let mut commits: Vec<Commit> = ordered
        .iter()
        .map(|c| {
            let key = author_key(&c.author.email, &c.author.name);
            authors
                .entry(key.clone())
                .or_insert_with(|| make_author(&c.author.name, &c.author.email));
            let own = lane_of
                .get(c.oid.as_str())
                .and_then(|l| usize::try_from(*l).ok())
                .unwrap_or(head);
            Commit {
                id: c.oid.clone(),
                lane: remap.get(own).copied().unwrap_or(0),
                parents: c.parents.clone(),
                msg: c.subject.clone(),
                author: key,
                seq: u32::try_from(seq(&c.oid)).unwrap_or(u32::MAX),
                ts: c.author.time.saturating_mul(1000),
                committed: c.committed.map(|t| t.saturating_mul(1000)),
                tags: tags_at.get(c.oid.as_str()).cloned().unwrap_or_default(),
                body: String::new(),
                co: Vec::new(),
                ..Commit::default()
            }
        })
        .collect();

    let stashes: Vec<Stash> = refs
        .stashes
        .iter()
        .map(|s| Stash {
            base: s.base_oid.clone(),
            msg: s.message.clone(),
            files: Vec::new(),
        })
        .collect();
    let remotes: Vec<RemoteBranches> = refs
        .remotes
        .iter()
        .map(|g| RemoteBranches {
            remote: g.remote.clone(),
            branches: g
                .refs
                .iter()
                .filter(|r| !r.name.ends_with("/HEAD"))
                .map(|r| BranchRef {
                    name: short_ref(&r.name).to_owned(),
                    at: target_of(r).to_owned(),
                })
                .collect(),
        })
        .collect();

    // ---- merged work: folded into its merge commits (the others numbered again), or named lanes
    let mut sorted_lanes = sorted_lanes;
    let folds = if show_merged {
        Vec::new()
    } else {
        let folded = fold_merged(&mut commits, &mut sorted_lanes);
        for r in &mut remap {
            *r = folded.lane_map.get(*r).copied().flatten().unwrap_or(0);
        }
        folded.folds
    };
    let hints = ChainHints {
        stash_branches: refs
            .stashes
            .iter()
            .filter_map(|s| stash_branch(&s.message).map(|b| (s.base_oid.as_str(), b)))
            .collect(),
    };
    name_merged_lanes(&commits, &mut sorted_lanes, &hints);
    tell_apart(&mut sorted_lanes, &commits);

    let mut branches: Vec<LocalBranch> = refs
        .local
        .iter()
        .map(|r| LocalBranch {
            name: short_ref(&r.name).to_owned(),
            at: target_of(r).to_owned(),
            current: Some(r.name.as_str()) == head_ref,
            upstream: r.upstream.as_deref().map(|u| short_ref(u).to_owned()),
            ahead: r.track.as_ref().map_or(0, |t| t.ahead),
            behind: r.track.as_ref().map_or(0, |t| t.behind),
            lane: lanes
                .iter()
                .position(|l| l.ref_name.as_deref() == Some(r.name.as_str()))
                .and_then(|i| remap.get(i).copied()),
        })
        .collect();
    branches.sort_by(|a, b| locale_compare(&a.name, &b.name));

    let head_index = remap.get(head).copied().unwrap_or(0);
    let head_name = match (refs.head.kind, head_ref) {
        (HeadKind::Detached, _) => prefix(refs.head.oid.as_deref().unwrap_or("HEAD"), 7).to_owned(),
        (_, Some(r)) => short_ref(r).to_owned(),
        (_, None) => sorted_lanes
            .get(head_index)
            .map_or_else(|| "HEAD".to_owned(), |l| l.name.clone()),
    };
    // Folded commits were loaded too ("Load older" asks for more than this).
    let loaded = commits.len() + folds.iter().map(|f| f.commits.len()).sum::<usize>();
    RepoSnapshot {
        folds,
        repo_id: repo_id.to_owned(),
        path: path.to_owned(),
        name: base_name(path).to_owned(),
        commits,
        lanes: sorted_lanes,
        head: head_index,
        head_name,
        head_state: match refs.head.kind {
            HeadKind::Branch => HeadState::Branch,
            HeadKind::Detached => HeadState::Detached,
            HeadKind::Unborn => HeadState::Unborn,
        },
        wip: wip_files(status),
        stashes,
        refs: pills,
        branches,
        tags,
        remotes,
        authors,
        operation: operation_of(status),
        conflicted: conflicted_paths(status),
        journal,
        loaded,
        complete,
        generations: None,
    }
}

/// A run of commits no branch claims, with the time it spans (TS `chains`).
struct Chain<'a> {
    tip: &'a str,
    start: i64,
    end: i64,
}

/// The first-parent history of branches beyond the lane budget: its commits, the time
/// it spans, and the branches whose tip it is (name, local or remote).
struct OverflowChain<'a> {
    members: Vec<&'a str>,
    start: i64,
    end: i64,
    names: Vec<(String, LaneKind)>,
}

/// Packs spans of time (`start`, `end`; sorted by start) into at most `max_lanes` lanes: a
/// chain takes the first lane free before its start, a new lane while fewer than `max_lanes`
/// exist, else the lane that frees up first (overlap is drawn, nothing is lost). The lane of
/// each chain, and how many lanes there are.
fn pack_lanes(extents: &[(i64, i64)], max_lanes: usize) -> (Vec<usize>, usize) {
    let mut ends: Vec<i64> = Vec::new();
    let mut slots = Vec::with_capacity(extents.len());
    for &(start, end) in extents {
        let slot = if let Some(slot) = ends.iter().position(|e| *e < start) {
            slot
        } else if ends.len() < max_lanes.max(1) {
            ends.push(-1);
            ends.len() - 1
        } else {
            let min = ends.iter().copied().min().unwrap_or(-1);
            ends.iter().position(|e| *e == min).unwrap_or(0)
        };
        if let Some(e) = ends.get_mut(slot) {
            *e = (*e).max(end);
        }
        slots.push(slot);
    }
    (slots, ends.len())
}

/// The folder every name in `names` starts with, up to and with its last shared `/`
/// (`origin/dependabot/npm/`); `""` for fewer than two names or none shared.
fn shared_folder(names: &[String]) -> &str {
    let [first, rest @ ..] = names else {
        return "";
    };
    if rest.is_empty() {
        return "";
    }
    let mut end = first.rfind('/').map_or(0, |i| i + 1);
    while end > 0 && !rest.iter().all(|n| n.starts_with(&first[..end])) {
        end = first[..end - 1].rfind('/').map_or(0, |i| i + 1);
    }
    &first[..end]
}

/// A lane shared by branches beyond the lane budget, in the colour of the first. Its name lists
/// the branches without the folder they share (`pkg-1, pkg-2, pkg-3` for
/// `origin/dependabot/npm/pkg-1`, ...; past three `a, b, c +2`), so the bar shows what tells
/// them apart; every full name is in [`Lane::names`] (the tooltip and the accessible
/// description). The second line counts them: `3 more remote branches`.
fn overflow_lane(names: &[(String, LaneKind)]) -> Lane {
    let list: Vec<String> = names.iter().map(|(n, _)| n.clone()).collect();
    let n = list.len();
    let remote = names.iter().filter(|(_, k)| *k == LaneKind::Remote).count();
    let what = if remote == n {
        "remote "
    } else if remote == 0 {
        "local "
    } else {
        ""
    };
    let note = if n == 1 {
        format!("1 more {what}branch")
    } else {
        format!("{n} more {what}branches")
    };
    let folder = shared_folder(&list).len();
    let short: Vec<&str> = list.iter().map(|x| &x[folder..]).collect();
    let name = if short.len() > 3 {
        format!("{} +{}", short[..3].join(", "), short.len() - 3)
    } else {
        short.join(", ")
    };
    let first = list.first().map_or("", String::as_str);
    Lane {
        name,
        names: list.clone(),
        note: Some(note),
        ..lane(String::new(), lane_color(first), LaneKind::Overflow, None)
    }
}

/// The first `n` characters (TS `slice(0, n)` on ASCII object ids).
fn prefix(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

fn to_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests;
