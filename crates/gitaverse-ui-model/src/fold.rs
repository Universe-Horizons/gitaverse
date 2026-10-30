//! Merged work folded into its merge commit (Rust addition).
//!
//! The commits of a branch that was merged and then deleted are reached by no branch's first
//! parents. The layout used to pack them into grey "merged branches" rows; now they are folded
//! away by default: removed from the graph, the columns compacted, and kept beside the history
//! as a [`Fold`] of the merge commit that brought them in. The merge shows a chip with the
//! branch name recovered from its message ([`merged_branch_name`]), the details panel lists the
//! folded commits, and a jump to one of them lands on its merge. With "Show merged work" on, the
//! rows come back, named after the recovered branches ([`name_merged_lanes`]).
//!
//! Folding runs once per snapshot ([`fold_merged`], from the layout); the graph looks folds up
//! by position in its index, so a frame does no folding work.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::types::{Churn, Commit, Lane, LaneKind};

/// The colour of the lanes of merged work.
pub const MERGED_LANE_COLOR: &str = "#7C8597";

/// The name shown when a merge message names no branch.
pub const UNKNOWN_MERGED: &str = "merged branch";

/// The name of a lane of merged history no merge commit names (a tag or a stash keeps it).
pub const DELETED_BRANCH: &str = "deleted branch";

/// The work of merged and deleted branches folded into the merge commit that brought it in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    /// The merge commit (drawn in the graph).
    pub merge: String,
    /// The branch name recovered from the merge's message (`#12 feature/x`), or
    /// [`UNKNOWN_MERGED`].
    pub name: String,
    /// The folded commits, newest first. Each takes the merge's lane and column, so a jump to
    /// one scrolls to its merge.
    pub commits: Vec<Commit>,
}

/// A branch name read from a merge commit's message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedName {
    /// The branch (`feature/x`), without a remote name.
    pub branch: String,
    /// The pull request number, when the message has one.
    pub pr: Option<u64>,
}

impl MergedName {
    /// `#12 feature/x`, or `feature/x` without a pull request.
    pub fn label(&self) -> String {
        match self.pr {
            Some(n) => format!("#{n} {}", self.branch),
            None => self.branch.clone(),
        }
    }
}

/// The text between the first pair of single quotes at the start of `s`, and what follows.
fn quoted(s: &str) -> Option<(&str, &str)> {
    let rest = s.strip_prefix('\'')?;
    let end = rest.find('\'')?;
    let name = &rest[..end];
    (!name.is_empty()).then(|| (name, &rest[end + 1..]))
}

/// A pull request number: the digits at the start of `s` (after `#`).
fn pr_number(s: &str) -> Option<(u64, &str)> {
    let digits = s.strip_prefix('#')?;
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    let n = digits[..end].parse().ok()?;
    Some((n, &digits[end..]))
}

/// The branch a merge commit's subject names, from the messages git and the hosting services
/// write:
///
/// - `Merge branch 'X'`, `Merge branch 'X' into Y`, `Merge branch 'X' of <url>` (git), and
///   `Merge branch 'X' into 'Y'` (GitLab);
/// - `Merge remote-tracking branch 'origin/X'` (git; the remote name is dropped);
/// - `Merge pull request #N from owner/X` (GitHub; the owner is dropped);
/// - `Merged in X (pull request #N)` (Bitbucket).
///
/// `None` for any other subject (a merge with a hand-written message, `Merge tag`, ...).
pub fn merged_branch_name(subject: &str) -> Option<MergedName> {
    let s = subject.lines().next().unwrap_or("").trim();
    let plain = |branch: &str| {
        let branch = branch.trim();
        (!branch.is_empty()).then(|| MergedName {
            branch: branch.to_owned(),
            pr: None,
        })
    };
    if let Some(rest) = s.strip_prefix("Merge branch ") {
        // `'X'` followed by nothing, ` into Y`, ` into 'Y'` or ` of <url>`.
        let (name, _) = quoted(rest)?;
        return plain(name);
    }
    if let Some(rest) = s.strip_prefix("Merge remote-tracking branch ") {
        let (name, _) = quoted(rest)?;
        let branch = name.split_once('/').map_or(name, |(_, b)| b);
        return plain(branch);
    }
    if let Some(rest) = s.strip_prefix("Merge pull request ") {
        let (n, rest) = pr_number(rest)?;
        let source = rest.strip_prefix(" from ")?.split_whitespace().next()?;
        let branch = source.split_once('/').map_or(source, |(_, b)| b);
        return plain(branch).map(|m| MergedName { pr: Some(n), ..m });
    }
    if let Some(rest) = s.strip_prefix("Merged in ") {
        let (branch, tail) = rest.split_once(" (pull request ")?;
        let (n, _) = pr_number(tail)?;
        return plain(branch).map(|m| MergedName { pr: Some(n), ..m });
    }
    None
}

/// The name a merge's chip shows: [`merged_branch_name`]'s label, or [`UNKNOWN_MERGED`].
pub fn merged_label(subject: &str) -> String {
    merged_branch_name(subject).map_or_else(|| UNKNOWN_MERGED.to_owned(), |m| m.label())
}

/// `3 commits`, `1 commit`.
pub fn commits_label(n: usize) -> String {
    format!("{n} {}", if n == 1 { "commit" } else { "commits" })
}

/// The chip of a merge commit: `feature/x · 3 commits · +120 −14`, the sizes only when known.
pub fn chip_label(fold: &Fold, churn: Option<Churn>) -> String {
    let mut out = format!("{} · {}", fold.name, commits_label(fold.commits.len()));
    if let Some(ch) = churn {
        let _ = write!(
            out,
            " · +{} −{}",
            crate::graph::kfmt(ch.add),
            crate::graph::kfmt(ch.del)
        );
    }
    out
}

/// What the details header says of a folded commit in place of its lane (which is its
/// merge's): `Merged into main · 1a2b3c4`, the merge's lane and short SHA; `Merged into
/// 1a2b3c4` when that lane has no name.
pub fn merged_into_label(merge: &str, lane: &str) -> String {
    let sha = crate::demo::short_sha(merge);
    if lane.is_empty() {
        format!("Merged into {sha}")
    } else {
        format!("Merged into {lane} · {sha}")
    }
}

/// The accessible part of a merge's name: `merged feature/x, 3 commits`.
pub fn fold_a11y(fold: &Fold) -> String {
    format!(
        "merged {}, {}",
        fold.name,
        commits_label(fold.commits.len())
    )
}

/// A run of merged history joined by first parents, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Chain {
    /// Positions in the commit list, the tip first.
    members: Vec<usize>,
    /// The oldest commit that merged the tip (as a second or further parent).
    merge: Option<usize>,
}

/// The chains of the commits marked in `merged` (positions into `commits`): walking first
/// parents from the newest tip not yet taken, as the layout claims them.
fn merged_chains(commits: &[Commit], merged: &[bool]) -> Vec<Chain> {
    let pos: HashMap<&str, usize> = commits
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.as_str(), i))
        .collect();
    let mut by_col: Vec<usize> = (0..commits.len()).collect();
    by_col.sort_by_key(|&i| commits[i].col);
    // The oldest child of each commit that has it as a second or further parent.
    let mut merged_by: HashMap<&str, usize> = HashMap::new();
    for &i in &by_col {
        for p in commits[i].parents.iter().skip(1) {
            merged_by.entry(p.as_str()).or_insert(i);
        }
    }
    let mut taken = vec![false; commits.len()];
    let mut out = Vec::new();
    for &tip in by_col.iter().rev() {
        if !merged.get(tip).copied().unwrap_or(false) || taken[tip] {
            continue;
        }
        let mut members = Vec::new();
        let mut cur = Some(tip);
        while let Some(i) = cur {
            if taken[i] || !merged.get(i).copied().unwrap_or(false) {
                break;
            }
            taken[i] = true;
            members.push(i);
            cur = commits[i]
                .parents
                .first()
                .and_then(|p| pos.get(p.as_str()).copied());
        }
        out.push(Chain {
            members,
            merge: merged_by.get(commits[tip].id.as_str()).copied(),
        });
    }
    out
}

/// Which commits sit on a lane of merged history.
fn on_merged_lanes(commits: &[Commit], lanes: &[Lane]) -> Vec<bool> {
    commits
        .iter()
        .map(|c| {
            lanes
                .get(c.lane)
                .is_some_and(|l| l.kind == Some(LaneKind::Merged))
        })
        .collect()
}

/// What [`fold_merged`] did besides changing the lists.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Folded {
    /// The folds, by merge column (oldest first).
    pub folds: Vec<Fold>,
    /// The new index of each old lane; `None` for a lane of merged history that is gone.
    pub lane_map: Vec<Option<usize>>,
}

/// Folds the commits of the [`LaneKind::Merged`] lanes into the merge commits that brought
/// them in: they leave `commits`, the columns are compacted so no gap remains, and lanes left
/// without commits are removed. A chain merged into another folded chain goes with it into
/// the outer merge; a chain no merge commit reaches (a tag or a stash keeps it) stays on its
/// lane. `commits` is in column order.
pub fn fold_merged(commits: &mut Vec<Commit>, lanes: &mut Vec<Lane>) -> Folded {
    let merged = on_merged_lanes(commits, lanes);
    if !merged.contains(&true) {
        return Folded {
            folds: Vec::new(),
            lane_map: (0..lanes.len()).map(Some).collect(),
        };
    }
    let chains = merged_chains(commits, &merged);
    let mut chain_of: HashMap<usize, usize> = HashMap::new();
    for (k, ch) in chains.iter().enumerate() {
        for &m in &ch.members {
            chain_of.insert(m, k);
        }
    }
    // The drawn merge each chain folds into: follow merges that are themselves folded.
    let anchor = |k: usize| {
        let mut k = k;
        for _ in 0..=chains.len() {
            let m = chains[k].merge?;
            match chain_of.get(&m) {
                Some(&outer) => k = outer,
                None => return Some(m),
            }
        }
        None
    };
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for (k, ch) in chains.iter().enumerate() {
        if let Some(m) = anchor(k) {
            groups
                .entry(m)
                .or_default()
                .extend(ch.members.iter().copied());
        }
    }
    let mut folded = vec![false; commits.len()];
    for &i in groups.values().flatten() {
        folded[i] = true;
    }

    // Lanes: a lane of merged history without commits left goes.
    let mut used = vec![false; lanes.len()];
    for (i, c) in commits.iter().enumerate() {
        if !folded[i]
            && let Some(u) = used.get_mut(c.lane)
        {
            *u = true;
        }
    }
    let mut lane_map = Vec::with_capacity(lanes.len());
    let mut next = 0;
    for (i, l) in lanes.iter().enumerate() {
        if l.kind == Some(LaneKind::Merged) && !used[i] {
            lane_map.push(None);
        } else {
            lane_map.push(Some(next));
            next += 1;
        }
    }
    let mut k = 0;
    lanes.retain(|_| {
        let keep = lane_map[k].is_some();
        k += 1;
        keep
    });

    // Columns: kept commits are numbered again in column order.
    let mut by_col: Vec<usize> = (0..commits.len()).collect();
    by_col.sort_by_key(|&i| commits[i].col);
    let mut new_col = vec![0_u32; commits.len()];
    let mut col = 0_u32;
    for &i in &by_col {
        if !folded[i] {
            new_col[i] = col;
            col += 1;
        }
    }
    let lane_of = |old: usize| lane_map.get(old).copied().flatten().unwrap_or(0);
    let mut folds: Vec<Fold> = groups
        .into_iter()
        .map(|(m, mut members)| {
            members.sort_by_key(|&i| std::cmp::Reverse(commits[i].col));
            let merge = &commits[m];
            Fold {
                merge: merge.id.clone(),
                name: merged_label(&merge.msg),
                commits: members
                    .into_iter()
                    .map(|i| Commit {
                        lane: lane_of(merge.lane),
                        col: new_col[m],
                        ..commits[i].clone()
                    })
                    .collect(),
            }
        })
        .collect();
    folds.sort_by_key(|f| f.commits.first().map_or(0, |c| c.col));
    let mut i = 0;
    commits.retain_mut(|c| {
        let keep = !folded[i];
        c.col = new_col[i];
        c.lane = lane_of(c.lane);
        i += 1;
        keep
    });
    Folded { folds, lane_map }
}

/// Names the [`LaneKind::Merged`] lanes after the branches merged from them: the recovered
/// names of their chains, oldest first (`feature/a, fix/b +2`), or [`DELETED_BRANCH`] when no
/// merge commit names them.
pub fn name_merged_lanes(commits: &[Commit], lanes: &mut [Lane]) {
    let merged = on_merged_lanes(commits, lanes);
    if !merged.contains(&true) {
        return;
    }
    let mut names: HashMap<usize, Vec<String>> = HashMap::new();
    let mut chains = merged_chains(commits, &merged);
    // Oldest chain first.
    chains.reverse();
    for ch in chains {
        let Some(&tip) = ch.members.first() else {
            continue;
        };
        let name = ch
            .merge
            .and_then(|m| commits.get(m))
            .map_or_else(|| DELETED_BRANCH.to_owned(), |m| merged_label(&m.msg));
        let list = names.entry(commits[tip].lane).or_default();
        if !list.contains(&name) {
            list.push(name);
        }
    }
    for (li, list) in names {
        let Some(lane) = lanes.get_mut(li) else {
            continue;
        };
        lane.name = match list.as_slice() {
            [] => DELETED_BRANCH.to_owned(),
            [one] => one.clone(),
            [a, b] => format!("{a}, {b}"),
            [a, b, rest @ ..] => format!("{a}, {b} +{}", rest.len()),
        };
    }
}

/// The inverse of [`fold_merged`] for the demo: the folded commits back in the history (in
/// time order, each fold on a lane of its own named after it).
pub fn unfold_merged(
    commits: &[Commit],
    lanes: &[Lane],
    folds: &[Fold],
) -> (Vec<Commit>, Vec<Lane>) {
    let mut lanes = lanes.to_vec();
    let mut all: Vec<Commit> = commits.to_vec();
    for f in folds {
        let li = lanes.len();
        lanes.push(Lane {
            name: f.name.clone(),
            color: MERGED_LANE_COLOR.to_owned(),
            kind: Some(LaneKind::Merged),
            ..Lane::default()
        });
        all.extend(f.commits.iter().map(|c| Commit {
            lane: li,
            ..c.clone()
        }));
    }
    // Time order; a commit stays after the commits drawn before it at the same time.
    all.sort_by_key(|c| c.ts);
    for (i, c) in all.iter_mut().enumerate() {
        c.col = u32::try_from(i).unwrap_or(u32::MAX);
    }
    (all, lanes)
}

/// The size of a fold's work: the merge's own size against its first parent when it is
/// known (`merge_churn`), else the sum of the folded commits' sizes when every one is known.
pub fn fold_churn(
    fold: &Fold,
    merge_churn: Option<Churn>,
    commit_churn: impl Fn(&Commit) -> Option<Churn>,
) -> Option<Churn> {
    if merge_churn.is_some() {
        return merge_churn;
    }
    let mut total = Churn::default();
    for c in &fold.commits {
        let ch = commit_churn(c)?;
        total.add += ch.add;
        total.del += ch.del;
        total.files += ch.files;
    }
    Some(total)
}

#[cfg(test)]
mod tests;
