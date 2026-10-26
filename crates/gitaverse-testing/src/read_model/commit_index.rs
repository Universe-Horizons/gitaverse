//! Ancestry queries and revision walks over an in-memory commit list (port of
//! `read-model/commit-index.ts`).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use gitaverse_domain::{AheadBehind, Commit, Oid};

/// Walk orders: git's `--topo-order` and `--date-order` (also the default log order here).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WalkOrder {
    Topo,
    Date,
}

/// Commits by id with ancestry helpers. Parents missing from the list (shallow) are ignored.
#[derive(Debug, Clone, Default)]
pub(crate) struct CommitIndex {
    by_oid: HashMap<Oid, Commit>,
    /// Position in the scenario's list; breaks ties deterministically.
    position: HashMap<Oid, usize>,
    order: Vec<Oid>,
}

fn n32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl CommitIndex {
    pub(crate) fn new(commits: &[Commit]) -> Self {
        let mut index = Self::default();
        for (i, c) in commits.iter().enumerate() {
            if !index.by_oid.contains_key(&c.oid) {
                index.order.push(c.oid.clone());
            }
            index.by_oid.insert(c.oid.clone(), c.clone());
            index.position.insert(c.oid.clone(), i);
        }
        index
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.by_oid.len()
    }

    pub(crate) fn get(&self, oid: &Oid) -> Option<&Commit> {
        self.by_oid.get(oid)
    }

    pub(crate) fn has(&self, oid: &Oid) -> bool {
        self.by_oid.contains_key(oid)
    }

    /// Every commit id, in scenario order.
    #[cfg(test)]
    pub(crate) fn oids(&self) -> &[Oid] {
        &self.order
    }

    /// Commits whose id starts with `prefix` (lower-case hex), in scenario order.
    pub(crate) fn by_prefix(&self, prefix: &str) -> Vec<Oid> {
        self.order
            .iter()
            .filter(|o| o.as_str().starts_with(prefix))
            .cloned()
            .collect()
    }

    /// Parents present in the index (all, or only the first with `first_parent`).
    pub(crate) fn parents(&self, oid: &Oid, first_parent: bool) -> Vec<Oid> {
        let Some(c) = self.by_oid.get(oid) else {
            return Vec::new();
        };
        let take = if first_parent { 1 } else { c.parents.len() };
        c.parents
            .iter()
            .take(take)
            .filter(|p| self.by_oid.contains_key(*p))
            .cloned()
            .collect()
    }

    /// `tips` and every commit reachable from them.
    pub(crate) fn ancestors(&self, tips: &[Oid], first_parent: bool) -> HashSet<Oid> {
        let mut seen = HashSet::new();
        let mut stack: Vec<Oid> = tips.iter().filter(|t| self.has(t)).cloned().collect();
        while let Some(t) = stack.pop() {
            if !seen.insert(t.clone()) {
                continue;
            }
            for p in self.parents(&t, first_parent) {
                if !seen.contains(&p) {
                    stack.push(p);
                }
            }
        }
        seen
    }

    /// True when `a` is `b` or an ancestor of `b`.
    pub(crate) fn is_ancestor(&self, a: &Oid, b: &Oid) -> bool {
        self.ancestors(std::slice::from_ref(b), false).contains(a)
    }

    /// A best common ancestor of `a` and `b` (one that is not an ancestor of another common
    /// ancestor), preferring the newest committer time, then scenario order; `None` when the
    /// histories are unrelated.
    pub(crate) fn merge_base(&self, a: &Oid, b: &Oid) -> Option<Oid> {
        let pa = self.ancestors(std::slice::from_ref(a), false);
        let common: HashSet<Oid> = self
            .ancestors(std::slice::from_ref(b), false)
            .into_iter()
            .filter(|x| pa.contains(x))
            .collect();
        // The common set is closed under ancestry, so a common ancestor is dominated by another
        // one exactly when one of its direct children is common.
        let mut dominated = HashSet::new();
        for x in &common {
            for p in self.parents(x, false) {
                if common.contains(&p) {
                    dominated.insert(p);
                }
            }
        }
        let mut best: Vec<Oid> = common
            .into_iter()
            .filter(|x| !dominated.contains(x))
            .collect();
        best.sort_by(|x, y| self.compare_newest(x, y));
        best.into_iter().next()
    }

    /// Commits in `a` not in `b` (ahead) and in `b` not in `a` (behind).
    pub(crate) fn ahead_behind(&self, a: &Oid, b: &Oid) -> AheadBehind {
        let sa = self.ancestors(std::slice::from_ref(a), false);
        let sb = self.ancestors(std::slice::from_ref(b), false);
        AheadBehind {
            ahead: n32(sa.iter().filter(|x| !sb.contains(*x)).count()),
            behind: n32(sb.iter().filter(|x| !sa.contains(*x)).count()),
        }
    }

    /// Commits reachable from `include` but not from `exclude`, children always before
    /// parents. `Date`: among ready commits the newest committer time first; `Topo`: reverse
    /// post-order of a depth-first walk, which keeps each line of history together.
    pub(crate) fn walk(
        &self,
        include: &[Oid],
        exclude: &[Oid],
        order: WalkOrder,
        first_parent: bool,
    ) -> Vec<Oid> {
        let hidden = self.ancestors(exclude, false);
        let members: HashSet<Oid> = self
            .ancestors(include, first_parent)
            .into_iter()
            .filter(|x| !hidden.contains(x))
            .collect();
        match order {
            WalkOrder::Topo => self.topo(include, &members, first_parent),
            WalkOrder::Date => self.date_order(&members, first_parent),
        }
    }

    fn compare_newest(&self, x: &Oid, y: &Oid) -> Ordering {
        let time = |o: &Oid| self.by_oid.get(o).map_or(0, |c| c.committer.time);
        let pos = |o: &Oid| self.position.get(o).copied().unwrap_or(0);
        time(y).cmp(&time(x)).then_with(|| pos(x).cmp(&pos(y)))
    }

    fn date_order(&self, members: &HashSet<Oid>, first_parent: bool) -> Vec<Oid> {
        let mut pending: HashMap<Oid, usize> = members.iter().map(|m| (m.clone(), 0)).collect();
        for m in members {
            for p in self.parents(m, first_parent) {
                if let Some(n) = pending.get_mut(&p) {
                    *n += 1;
                }
            }
        }
        let mut ready: Vec<Oid> = members
            .iter()
            .filter(|m| pending.get(*m) == Some(&0))
            .cloned()
            .collect();
        let mut out = Vec::with_capacity(members.len());
        while !ready.is_empty() {
            ready.sort_by(|x, y| self.compare_newest(x, y));
            let next = ready.remove(0);
            for p in self.parents(&next, first_parent) {
                if let Some(left) = pending.get_mut(&p) {
                    *left -= 1;
                    if *left == 0 {
                        ready.push(p);
                    }
                }
            }
            out.push(next);
        }
        out
    }

    fn topo(&self, include: &[Oid], members: &HashSet<Oid>, first_parent: bool) -> Vec<Oid> {
        let mut post = Vec::with_capacity(members.len());
        let mut visited: HashSet<Oid> = HashSet::new();
        // Iterative DFS; tips in reverse so the first tip ends up first after reversal.
        let tips: Vec<&Oid> = include
            .iter()
            .filter(|t| members.contains(*t))
            .rev()
            .collect();
        for tip in tips {
            if !visited.insert(tip.clone()) {
                continue;
            }
            let mut stack: Vec<(Oid, usize)> = vec![(tip.clone(), 0)];
            while let Some((top, next)) = stack.last().cloned() {
                let ps: Vec<Oid> = self
                    .parents(&top, first_parent)
                    .into_iter()
                    .filter(|p| members.contains(p))
                    .collect();
                // Visit later parents first so the first parent's line ends up nearest its
                // child.
                if next < ps.len() {
                    if let Some(entry) = stack.last_mut() {
                        entry.1 += 1;
                    }
                    let p = &ps[ps.len() - 1 - next];
                    if visited.insert(p.clone()) {
                        stack.push((p.clone(), 0));
                    }
                } else {
                    post.push(top);
                    stack.pop();
                }
            }
        }
        post.reverse();
        post
    }
}
