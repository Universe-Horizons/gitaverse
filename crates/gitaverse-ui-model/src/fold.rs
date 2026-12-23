//! Merged work folded into its merge commit (Rust addition).
//!
//! The commits of a branch that was merged (and whose branch is gone) are reached by no
//! branch's first parents. The layout packs them into grey lanes of merged history; by default
//! they are folded away: removed from the graph, the others moved together, and kept beside the
//! history as a [`Fold`] of the merge commit that brought them in. The merge shows a chip with
//! the branch name recovered from its message ([`merged_names`], which reads the formats git
//! and the hosting services write), the details panel lists the folded commits, and a jump to
//! one of them lands on its merge. With "Show merged work" on, they come back on lanes named after
//! what each run of history came from ([`ChainSource`], [`name_merged_lanes`]): the merge's
//! message, a stash or a tag that keeps it, and only when nothing names it a neutral label
//! (`merged into main · 2e0d204`, `not on a branch · a10148a`).
//!
//! Folding runs once per snapshot ([`fold_merged`], from the layout); the graph looks folds up
//! by position in its index, so a frame does no folding work.

use std::collections::{BTreeMap, HashMap};

use crate::types::{Churn, Commit, Lane, LaneKind};

/// The colour of the lanes of merged work.
pub const MERGED_LANE_COLOR: &str = "#7C8597";

/// The work of merged branches folded into the merge commit that brought it in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    /// The merge commit (drawn in the graph).
    pub merge: String,
    /// The branch name recovered from the merge's message (`#12 feature/x`), or `merged into
    /// <target>` (the merge's lane) when the message names nothing.
    pub name: String,
    /// Whether the message named the work (`false`: `name` is the `merged into …` fallback).
    pub named: bool,
    /// The folded commits, newest first. Each takes the merge's lane and place in time, so a jump to
    /// one scrolls to its merge.
    pub commits: Vec<Commit>,
}

/// What a merge's message says it brought in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergedRef {
    /// A branch.
    Branch,
    /// A tag (`Merge tag 'v1.2'`).
    Tag,
}

/// A name read from a merge commit's message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedName {
    /// The branch (`feature/x`, the remote or owner dropped), or the tag (`v1.2`).
    pub name: Option<String>,
    /// Branch or tag.
    pub kind: MergedRef,
    /// The pull request number, when the message has one.
    pub pr: Option<u64>,
    /// The pull request's title when the message names no branch (Azure DevOps, Gerrit, a
    /// `(#N)` suffix).
    pub title: Option<String>,
}

impl MergedName {
    fn branch(name: &str) -> Option<Self> {
        let name = name.trim();
        (!name.is_empty()).then(|| Self {
            name: Some(name.to_owned()),
            kind: MergedRef::Branch,
            pr: None,
            title: None,
        })
    }

    fn with_pr(self, pr: u64) -> Self {
        Self {
            pr: Some(pr),
            ..self
        }
    }

    /// `#12 feature/x`, `feature/x`, `tag v1.2`, `#45 Add Azure pipeline`, `#45`, `"Title"`.
    pub fn label(&self) -> String {
        let name = self.name.as_ref().map(|n| match self.kind {
            MergedRef::Branch => n.clone(),
            MergedRef::Tag => format!("tag {n}"),
        });
        match (self.pr, name, &self.title) {
            (Some(n), Some(name), _) => format!("#{n} {name}"),
            (None, Some(name), _) => name,
            (Some(n), None, Some(t)) => format!("#{n} {t}"),
            (Some(n), None, None) => format!("#{n}"),
            (None, None, Some(t)) => format!("\"{t}\""),
            (None, None, None) => String::new(),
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

/// The quoted names at the start of `s` (`'a', 'b' and 'c'`), in order.
fn quoted_list(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some((name, tail)) = quoted(rest) {
        out.push(name);
        rest = [", and ", ", ", " and "]
            .iter()
            .find_map(|sep| tail.strip_prefix(sep))
            .unwrap_or("");
    }
    out
}

/// A pull request number: the digits at the start of `s` (after `#`).
fn pr_number(s: &str) -> Option<(u64, &str)> {
    let digits = s.strip_prefix('#')?;
    number(digits)
}

/// The digits at the start of `s`, and what follows.
fn number(s: &str) -> Option<(u64, &str)> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let n = s[..end].parse().ok()?;
    Some((n, &s[end..]))
}

/// `origin/feature/x` → `feature/x` (a remote or an owner before the first `/`).
fn after_first_slash(s: &str) -> &str {
    s.split_once('/').map_or(s, |(_, b)| b)
}

/// `owner:feature/x` or `~USER/repo:feature/x` → `feature/x`.
fn after_colon(s: &str) -> &str {
    s.rsplit_once(':').map_or(s, |(_, b)| b)
}

/// The first word of `s`.
fn first_word(s: &str) -> Option<&str> {
    s.split_whitespace().next()
}

/// A ` (#N)` suffix (a squash merge's title): the title before it and N.
fn pr_suffix(s: &str) -> Option<(&str, u64)> {
    let inner = s.strip_suffix(')')?;
    let (title, n) = inner.rsplit_once(" (#")?;
    let (n, rest) = number(n)?;
    (rest.is_empty() && !title.trim().is_empty()).then(|| (title.trim_end(), n))
}

/// Words a hand-written `Merge X` cannot be: the start of a message git writes.
const MERGE_WORDS: [&str; 7] = [
    "branch",
    "branches",
    "tag",
    "tags",
    "commit",
    "remote-tracking",
    "pull",
];

/// The names one subject (without a `(#N)` suffix) gives; see [`merged_names`].
fn names_of(s: &str) -> Vec<MergedName> {
    let branches = |list: Vec<&str>, strip_remote: bool| -> Vec<MergedName> {
        list.into_iter()
            .filter_map(|n| {
                MergedName::branch(if strip_remote {
                    after_first_slash(n)
                } else {
                    n
                })
            })
            .collect()
    };
    if let Some(rest) = s.strip_prefix("Merge branches ") {
        return branches(quoted_list(rest), false);
    }
    if let Some(rest) = s.strip_prefix("Merge branch ") {
        // `'X'` followed by nothing, ` into Y`, ` into 'Y'` or ` of <url>`.
        return quoted(rest)
            .and_then(|(name, _)| MergedName::branch(name))
            .into_iter()
            .collect();
    }
    for prefix in [
        "Merge remote-tracking branches ",
        "Merge remote branches ",
        "Merge remote-tracking branch ",
        "Merge remote branch ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return branches(quoted_list(rest), true);
        }
    }
    for prefix in ["Merge tags ", "Merge tag "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return quoted_list(rest)
                .into_iter()
                .map(|t| MergedName {
                    name: Some(t.to_owned()),
                    kind: MergedRef::Tag,
                    pr: None,
                    title: None,
                })
                .collect();
        }
    }
    if let Some(rest) = s.strip_prefix("Merge pull request ") {
        return pull_request(rest).into_iter().collect();
    }
    if let Some(rest) = s.strip_prefix("Merged in ") {
        // Bitbucket Cloud: `Merged in X (pull request #N)`.
        let found = rest
            .split_once(" (pull request ")
            .and_then(|(branch, tail)| {
                let (n, _) = pr_number(tail)?;
                MergedName::branch(branch).map(|m| m.with_pr(n))
            });
        return found.into_iter().collect();
    }
    if let Some(rest) = s.strip_prefix("Merged PR ") {
        // Azure DevOps: `Merged PR N: Title`.
        let found = number(rest).and_then(|(n, tail)| {
            let title = tail.strip_prefix(':')?.trim();
            Some(MergedName {
                name: None,
                kind: MergedRef::Branch,
                pr: Some(n),
                title: (!title.is_empty()).then(|| title.to_owned()),
            })
        });
        return found.into_iter().collect();
    }
    if let Some(rest) = s.strip_prefix("Merge \"") {
        // Gerrit: `Merge "Title"`.
        let title = rest.strip_suffix('"').unwrap_or(rest).trim();
        return (!title.is_empty())
            .then(|| MergedName {
                name: None,
                kind: MergedRef::Branch,
                pr: None,
                title: Some(title.to_owned()),
            })
            .into_iter()
            .collect();
    }
    if let Some(rest) = s.strip_prefix("Merge ") {
        // Hand-written: `Merge X` or `Merge X into Y`, X a single word.
        let words: Vec<&str> = rest.split_whitespace().collect();
        let x = match words.as_slice() {
            [x] | [x, "into", _] => *x,
            _ => return Vec::new(),
        };
        if x.contains(['\'', '"']) || MERGE_WORDS.contains(&x) {
            return Vec::new();
        }
        return MergedName::branch(x).into_iter().collect();
    }
    Vec::new()
}

/// The pull request merges after `Merge pull request `: GitHub `#N from owner/X` (or
/// `owner:X`), Bitbucket Server `#N in PROJ/repo from X to Y` (or `~USER/repo:X`), and
/// Gitea/Forgejo `'Title' (#N) from X into Y` (or `owner:X`).
fn pull_request(rest: &str) -> Option<MergedName> {
    if let Some((n, tail)) = pr_number(rest) {
        if let Some(src) = tail.strip_prefix(" from ") {
            let source = first_word(src)?;
            let branch = if source.contains(':') {
                after_colon(source)
            } else {
                after_first_slash(source)
            };
            return MergedName::branch(branch).map(|m| m.with_pr(n));
        }
        if let Some(src) = tail.strip_prefix(" in ") {
            let (_, from) = src.split_once(" from ")?;
            let source = first_word(from)?;
            return MergedName::branch(after_colon(source)).map(|m| m.with_pr(n));
        }
        return None;
    }
    // The title may hold apostrophes (`'Don't crash' (#7)`): it ends at the last `' (#`.
    let title = rest.strip_prefix('\'')?;
    let end = title.rfind("' (#")?;
    let tail = &title[end + 1..];
    let (n, tail) = pr_number(tail.strip_prefix(" (")?)?;
    let from = tail.strip_prefix(") from ")?;
    let source = first_word(from)?;
    MergedName::branch(after_colon(source)).map(|m| m.with_pr(n))
}

/// The names a merge subject gives, one per merged parent (`parents[1..]`), in parent order,
/// from the messages git and the hosting services write (first line only):
///
/// | Subject | Name |
/// |---|---|
/// | `Merge branch 'X'`, `… into Y`, `… into 'Y'`, `… of <url>` | X |
/// | `Merge branches 'a', 'b' and 'c'` | a, b, c |
/// | `Merge remote-tracking branch 'origin/X'`, `Merge remote branch 'origin/X'` | X |
/// | `Merge tag 'v1.2'` | tag v1.2 |
/// | `Merge pull request #N from owner/X` (GitHub; also `owner:X`) | #N X |
/// | `Merge pull request #N in PROJ/repo from X to Y` (Bitbucket Server) | #N X |
/// | `Merge pull request 'Title' (#N) from X into Y` (Gitea/Forgejo) | #N X |
/// | `Merged in X (pull request #N)` (Bitbucket Cloud) | #N X |
/// | `Merged PR N: Title` (Azure DevOps) | #N Title |
/// | `Merge "Title"` (Gerrit) | "Title" |
/// | `Merge X into Y`, `Merge X` (X a single word) | X |
/// | any other subject ending in ` (#N)` (a squash merge's title) | #N Title |
///
/// Empty for a subject that names nothing (`Merge commit 'abc'`, `Fix the build`).
pub fn merged_names(subject: &str) -> Vec<MergedName> {
    let s = subject.lines().next().unwrap_or("").trim();
    let Some((title, n)) = pr_suffix(s) else {
        return names_of(s);
    };
    let mut names = names_of(title);
    match names.first_mut() {
        Some(first) if first.pr.is_none() => first.pr = Some(n),
        Some(_) => {}
        None => names.push(MergedName {
            name: None,
            kind: MergedRef::Branch,
            pr: Some(n),
            title: Some(title.to_owned()),
        }),
    }
    names
}

/// The name a merge subject gives to its parent number `parent` (1 for the second parent):
/// `merged_names(subject)[parent - 1]`, falling back to the first name when the message names
/// fewer branches than the merge has parents.
pub fn merged_name_for_parent(subject: &str, parent: usize) -> Option<MergedName> {
    let mut names = merged_names(subject);
    if parent >= 1 && parent <= names.len() {
        Some(names.swap_remove(parent - 1))
    } else {
        names.into_iter().next()
    }
}

/// The first name a merge subject gives (see [`merged_names`]).
pub fn merged_branch_name(subject: &str) -> Option<MergedName> {
    merged_names(subject).into_iter().next()
}

/// `merged into main`, or `merged` when the target lane has no name.
fn merged_into(target: &str) -> String {
    if target.is_empty() {
        "merged".to_owned()
    } else {
        format!("merged into {target}")
    }
}

/// `a`, `a, b`, `a, b +2`: the names of a shared lane, oldest first.
pub fn summarise_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a}, {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} +{}", rest.len()),
    }
}

/// `3 commits`, `1 commit`.
pub fn commits_label(n: usize) -> String {
    format!("{n} {}", if n == 1 { "commit" } else { "commits" })
}

/// What pointing at the chip of a merge commit says: `Show 3 commits merged from feature/x`,
/// then their size when it is known: `+1.9k −14`.
pub fn chip_tooltip(fold: &Fold, churn: Option<Churn>) -> String {
    let title = chip_title(fold);
    match churn {
        Some(ch) => {
            let (add, del) = (crate::graph::kfmt(ch.add), crate::graph::kfmt(ch.del));
            format!("{title}\n+{add} −{del}")
        }
        None => title,
    }
}

/// What the chip of a merge commit does, its accessible name: `Show 3 commits merged from
/// feature/x`, or `Show 3 commits merged into main` when the message named nothing.
pub fn chip_title(fold: &Fold) -> String {
    let n = commits_label(fold.commits.len());
    if fold.named {
        format!("Show {n} merged from {}", fold.name)
    } else {
        format!("Show {n} {}", fold.name)
    }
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

/// The heading of a fold in the details panel: `Merged from feature/x · 3 commits`, or
/// `Merged into main · 3 commits` when the message named nothing.
pub fn fold_heading(fold: &Fold) -> String {
    let n = commits_label(fold.commits.len());
    match fold.name.strip_prefix("merged into ") {
        Some(target) if !fold.named => format!("Merged into {target} · {n}"),
        _ if !fold.named => format!("Merged · {n}"),
        _ => format!("Merged from {} · {n}", fold.name),
    }
}

/// The accessible part of a merge's name: `merged feature/x, 3 commits`, or `merged into
/// main, branch name unknown, 3 commits` when the message named nothing.
pub fn fold_a11y(fold: &Fold) -> String {
    let n = commits_label(fold.commits.len());
    if fold.named {
        format!("merged {}, {n}", fold.name)
    } else {
        format!("{}, branch name unknown, {n}", fold.name)
    }
}

/// A run of merged history joined by first parents, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Chain {
    /// Positions in the commit list, the tip first.
    members: Vec<usize>,
    /// The oldest commit that merged the tip (as a second or further parent), and the
    /// tip's parent index in it.
    merge: Option<(usize, usize)>,
}

/// The chains of the commits marked in `merged` (positions into `commits`): walking first
/// parents from the newest tip not yet taken, as the layout claims them.
fn merged_chains(commits: &[Commit], merged: &[bool]) -> Vec<Chain> {
    let pos: HashMap<&str, usize> = commits
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.as_str(), i))
        .collect();
    let mut by_seq: Vec<usize> = (0..commits.len()).collect();
    by_seq.sort_by_key(|&i| commits[i].seq);
    // The oldest child of each commit that has it as a second or further parent.
    let mut merged_by: HashMap<&str, (usize, usize)> = HashMap::new();
    for &i in &by_seq {
        for (k, p) in commits[i].parents.iter().enumerate().skip(1) {
            merged_by.entry(p.as_str()).or_insert((i, k));
        }
    }
    let mut taken = vec![false; commits.len()];
    let mut out = Vec::new();
    for &tip in by_seq.iter().rev() {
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

/// The name of the lane a merge commit sits on, `""` for a lane of merged history or
/// branches without a lane (their names are not the merge's target).
fn target_of(commits: &[Commit], lanes: &[Lane], merge: usize) -> String {
    commits
        .get(merge)
        .and_then(|m| lanes.get(m.lane))
        .filter(|l| !matches!(l.kind, Some(LaneKind::Merged | LaneKind::Overflow)))
        .map(|l| l.name.clone())
        .unwrap_or_default()
}

/// Where a chain of merged history came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainSource {
    /// A merge commit brought it in: the name its message gives (if any), the merge's lane
    /// (`""` when it has none) and the merge's id.
    Merge {
        /// The name the merge's message gives this chain.
        name: Option<MergedName>,
        /// The name of the merge's lane.
        target: String,
        /// The merge commit's id.
        merge: String,
    },
    /// A stash made on it keeps it; the branch its message names.
    Stash {
        /// The branch (`WIP on feature/x:` → `feature/x`).
        branch: String,
    },
    /// A tag on it keeps it.
    Tag {
        /// The tag name.
        tag: String,
    },
    /// Nothing the snapshot lists keeps it (`refs/pull/*`, `refs/original/*`, ...).
    Loose {
        /// The chain's tip id.
        tip: String,
    },
}

impl ChainSource {
    /// The chain's name on a lane of merged history: `#12 feature/x`, `merged into main ·
    /// 2e0d204`, `feature/x` (a stash), `tag v0-spike`, `not on a branch · a10148a`.
    pub fn lane_label(&self) -> String {
        match self {
            Self::Merge { name: Some(n), .. } => n.label(),
            Self::Merge {
                name: None,
                target,
                merge,
            } => format!(
                "{} · {}",
                merged_into(target),
                crate::demo::short_sha(merge)
            ),
            Self::Stash { branch } => branch.clone(),
            Self::Tag { tag } => format!("tag {tag}"),
            Self::Loose { tip } => format!("not on a branch · {}", crate::demo::short_sha(tip)),
        }
    }

    /// Whether a merge brought the chain in.
    pub fn merged(&self) -> bool {
        matches!(self, Self::Merge { .. })
    }
}

/// What the layout knows beside the commits.
#[derive(Debug, Clone, Default)]
pub struct ChainHints<'a> {
    /// Stash base commit → the branch its message names (`WIP on X:` / `On X:`).
    pub stash_branches: HashMap<&'a str, &'a str>,
}

/// The branch a stash message names: `WIP on feature/x: 1a2b3c4 msg` → `feature/x`, `On x:
/// msg` → `x`; `None` for `(no branch)` or another message.
pub fn stash_branch(msg: &str) -> Option<&str> {
    let rest = msg
        .strip_prefix("WIP on ")
        .or_else(|| msg.strip_prefix("On "))?;
    let (branch, _) = rest.split_once(':')?;
    let branch = branch.trim();
    (!branch.is_empty() && branch != "(no branch)" && !branch.contains(' ')).then_some(branch)
}

/// Where `chain` came from: the merge that brought it in (named by its parent position),
/// else a stash made on one of its commits, else a tag on it (the tip-most first), else
/// nothing.
fn chain_source(
    commits: &[Commit],
    lanes: &[Lane],
    chain: &Chain,
    hints: &ChainHints<'_>,
) -> ChainSource {
    if let Some((m, parent)) = chain.merge
        && let Some(merge) = commits.get(m)
    {
        return ChainSource::Merge {
            name: merged_name_for_parent(&merge.msg, parent),
            target: target_of(commits, lanes, m),
            merge: merge.id.clone(),
        };
    }
    let members = || chain.members.iter().filter_map(|&i| commits.get(i));
    if let Some(branch) = members().find_map(|c| hints.stash_branches.get(c.id.as_str())) {
        return ChainSource::Stash {
            branch: (*branch).to_owned(),
        };
    }
    if let Some(tag) = members().find_map(|c| c.tags.first()) {
        return ChainSource::Tag { tag: tag.clone() };
    }
    ChainSource::Loose {
        tip: chain
            .members
            .first()
            .and_then(|&i| commits.get(i))
            .map(|c| c.id.clone())
            .unwrap_or_default(),
    }
}

/// What [`fold_merged`] did besides changing the lists.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Folded {
    /// The folds, by their merges (oldest first).
    pub folds: Vec<Fold>,
    /// The new index of each old lane; `None` for a lane of merged history that is gone.
    pub lane_map: Vec<Option<usize>>,
}

/// Folds the commits of the [`LaneKind::Merged`] lanes into the merge commits that brought
/// them in: they leave `commits`, the others are numbered again so no gap remains, and lanes left
/// without commits are removed. A chain merged into another folded chain goes with it into
/// the outer merge; a chain no merge commit reaches (a tag or a stash keeps it) stays on its
/// lane. A fold is named after the chains its merge brought in directly (each by its parent
/// position), or `merged into <target>` when the message names none. `commits` is in
/// order of time.
pub fn fold_merged(commits: &mut Vec<Commit>, lanes: &mut Vec<Lane>) -> Folded {
    let merged = on_merged_lanes(commits, lanes);
    if !merged.contains(&true) {
        return Folded {
            folds: Vec::new(),
            lane_map: (0..lanes.len()).map(Some).collect(),
        };
    }
    let chains = merged_chains(commits, &merged);
    // The merge commits' lane names, read before the lanes change.
    let target: HashMap<usize, String> = chains
        .iter()
        .filter_map(|ch| ch.merge)
        .map(|(m, _)| (m, target_of(commits, lanes, m)))
        .collect();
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
            let (m, _) = chains[k].merge?;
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

    // The kept commits are numbered again in their order in time.
    let mut by_seq: Vec<usize> = (0..commits.len()).collect();
    by_seq.sort_by_key(|&i| commits[i].seq);
    let mut new_seq = vec![0_u32; commits.len()];
    let mut seq = 0_u32;
    for &i in &by_seq {
        if !folded[i] {
            new_seq[i] = seq;
            seq += 1;
        }
    }
    let lane_of = |old: usize| lane_map.get(old).copied().flatten().unwrap_or(0);
    let mut folds: Vec<Fold> = groups
        .into_iter()
        .map(|(m, mut members)| {
            members.sort_by_key(|&i| std::cmp::Reverse(commits[i].seq));
            let merge = &commits[m];
            let (name, named) = fold_name(&chains, m, &merge.msg, &target);
            Fold {
                merge: merge.id.clone(),
                name,
                named,
                commits: members
                    .into_iter()
                    .map(|i| Commit {
                        lane: lane_of(merge.lane),
                        seq: new_seq[m],
                        ..commits[i].clone()
                    })
                    .collect(),
            }
        })
        .collect();
    folds.sort_by_key(|f| f.commits.first().map_or(0, |c| c.seq));
    let mut i = 0;
    commits.retain_mut(|c| {
        let keep = !folded[i];
        c.seq = new_seq[i];
        c.lane = lane_of(c.lane);
        i += 1;
        keep
    });
    Folded { folds, lane_map }
}

/// A fold's name: the labels of the chains the merge at `m` brought in directly, in parent
/// order (`feature/x`; `a, b` for an octopus), or `merged into <target>` (not named).
fn fold_name(
    chains: &[Chain],
    m: usize,
    msg: &str,
    target: &HashMap<usize, String>,
) -> (String, bool) {
    let mut direct: Vec<usize> = chains
        .iter()
        .filter_map(|ch| ch.merge.filter(|&(at, _)| at == m).map(|(_, p)| p))
        .collect();
    direct.sort_unstable();
    direct.dedup();
    let mut labels: Vec<String> = Vec::new();
    for p in direct {
        if let Some(n) = merged_name_for_parent(msg, p) {
            let label = n.label();
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
    }
    if labels.is_empty() {
        let target = target.get(&m).map_or("", String::as_str);
        (merged_into(target), false)
    } else {
        (summarise_names(&labels), true)
    }
}

/// Names the [`LaneKind::Merged`] lanes after what each chain on them came from
/// ([`ChainSource`]): the labels oldest first, deduplicated, in [`Lane::names`] (each with its
/// newest commit in [`Lane::tips`], and on a shared lane each commit's label in
/// [`Lane::chain_of`]), summarised in
/// [`Lane::name`] (`feature/a, fix/b +2`), and the second line in [`Lane::note`]: `merged`
/// (`merged · 3 branches`) when merges brought everything in, `9 merged · 1 not on a branch`
/// for a mix, else `not on a branch` (`tagged, not on a branch` or `kept by a stash` for a
/// single tag or stash).
pub fn name_merged_lanes(commits: &[Commit], lanes: &mut [Lane], hints: &ChainHints<'_>) {
    let merged = on_merged_lanes(commits, lanes);
    if !merged.contains(&true) {
        return;
    }
    let mut rows: HashMap<usize, Vec<(ChainSource, &Chain)>> = HashMap::new();
    let mut chains = merged_chains(commits, &merged);
    // Oldest chain first.
    chains.reverse();
    for ch in &chains {
        let Some(&tip) = ch.members.first() else {
            continue;
        };
        let source = chain_source(commits, lanes, ch, hints);
        rows.entry(commits[tip].lane)
            .or_default()
            .push((source, ch));
    }
    for (li, row) in rows {
        let Some(lane) = lanes.get_mut(li) else {
            continue;
        };
        let mut names: Vec<String> = Vec::new();
        // Positions of each name's newest commit.
        let mut tips: Vec<usize> = Vec::new();
        let mut chain_of: BTreeMap<String, usize> = BTreeMap::new();
        let mut merged_names = 0_usize;
        for (src, ch) in &row {
            let label = src.lane_label();
            let tip = ch.members[0];
            let k = if let Some(k) = names.iter().position(|n| *n == label) {
                if commits[tip].seq > commits[tips[k]].seq {
                    tips[k] = tip;
                }
                k
            } else {
                names.push(label);
                tips.push(tip);
                merged_names += usize::from(src.merged());
                names.len() - 1
            };
            for &m in &ch.members {
                chain_of.insert(commits[m].id.clone(), k);
            }
        }
        let sources: Vec<&ChainSource> = row.iter().map(|(src, _)| src).collect();
        let note = if merged_names == names.len() {
            if names.len() > 1 {
                format!("merged · {} branches", names.len())
            } else {
                "merged".to_owned()
            }
        } else if merged_names > 0 {
            // Mixed: `9 merged · 1 not on a branch`.
            format!(
                "{merged_names} merged · {} not on a branch",
                names.len() - merged_names
            )
        } else {
            match sources.as_slice() {
                [ChainSource::Tag { .. }] => "tagged, not on a branch".to_owned(),
                [ChainSource::Stash { .. }] => "kept by a stash".to_owned(),
                _ => "not on a branch".to_owned(),
            }
        };
        lane.name = summarise_names(&names);
        lane.chain_of = if names.len() > 1 {
            chain_of
        } else {
            BTreeMap::new()
        };
        lane.names = names;
        lane.tips = tips.into_iter().map(|i| commits[i].id.clone()).collect();
        lane.note = Some(note);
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
            names: vec![f.name.clone()],
            tips: f
                .commits
                .first()
                .map(|c| c.id.clone())
                .into_iter()
                .collect(),
            note: Some("merged".to_owned()),
            ..Lane::default()
        });
        all.extend(f.commits.iter().map(|c| Commit {
            lane: li,
            ..c.clone()
        }));
    }
    // Time order; a commit stays after the commits drawn before it at the same time.
    all.sort_by_key(Commit::committed_at);
    for (i, c) in all.iter_mut().enumerate() {
        c.seq = u32::try_from(i).unwrap_or(u32::MAX);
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
