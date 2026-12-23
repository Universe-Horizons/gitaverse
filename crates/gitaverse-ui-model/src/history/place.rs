//! How a [`History`] is computed: rows, strands, their spans, their columns, the links.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use super::{History, HistoryInput, Holder, Link, LinkKind, Place, Row, Span, Strand};
use crate::graph::is_main_line;
use crate::types::{Commit, LaneKind};

/// The bottom of a strand that left from a commit that is not loaded: it runs to the end.
const OPEN: usize = usize::MAX;

/// Columns that strands of shared lanes may open. Past them such a strand joins a column where
/// it only meets its own lane, so a repository with hundreds of branches stays readable.
pub(super) const SHARED_COLUMNS: usize = 80;

/// Where a strand's oldest commit hangs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Base {
    /// Nowhere: the first commit of a history.
    None,
    /// This commit.
    Commit(usize),
    /// A commit on a hidden lane, which would stand below this row.
    Hidden { pos: usize, above: usize },
    /// A commit that is not loaded.
    NotLoaded,
}

/// What takes a column, each by its index.
#[derive(Debug, Clone, Copy)]
enum Taker {
    Strand(usize),
    Detour(usize),
    Stash(usize),
}

/// The steps of [`History::new`], in order.
pub(super) struct Builder<'a> {
    input: HistoryInput<'a>,
    shown: Vec<bool>,
    out: History,
    /// Per strand: its rows.
    spans: Vec<(usize, usize)>,
    bases: Vec<Base>,
    stash_rows: Vec<Option<usize>>,
    /// Per stash: the commit it stands on.
    stash_bases: Vec<Option<usize>>,
    merges: Vec<MergeIn>,
    /// The row of the highest merge that brings in the newest commit of a strand.
    brought_in: HashMap<usize, usize>,
    /// Per column: its spans by their top.
    columns: Vec<BTreeMap<usize, Span>>,
}

impl<'a> Builder<'a> {
    pub(super) fn new(input: HistoryInput<'a>) -> Self {
        let mut shown = vec![false; input.lanes.len()];
        for &lane in input.visible {
            if let Some(s) = shown.get_mut(lane) {
                *s = true;
            }
        }
        let ids: HashMap<String, usize> = input
            .commits
            .iter()
            .enumerate()
            .map(|(pos, c)| (c.id.clone(), pos))
            .collect();
        // A stash made on folded work stands above the merge that holds it.
        let merge_of: HashMap<&str, &str> = input
            .folds
            .iter()
            .flat_map(|f| f.commits.iter().map(|c| (c.id.as_str(), f.merge.as_str())))
            .collect();
        let stash_bases = input
            .stashes
            .iter()
            .map(|s| {
                let merge = || ids.get(*merge_of.get(s.base.as_str())?);
                ids.get(&s.base).or_else(merge).copied()
            })
            .collect();
        Self {
            input,
            shown,
            out: History {
                ids,
                ..History::default()
            },
            spans: Vec::new(),
            bases: Vec::new(),
            stash_rows: vec![None; input.stashes.len()],
            stash_bases,
            merges: Vec::new(),
            brought_in: HashMap::new(),
            columns: Vec::new(),
        }
    }

    pub(super) fn build(mut self) -> History {
        let mut newest_first: Vec<usize> = (0..self.input.commits.len()).collect();
        newest_first.sort_by_key(|&pos| Reverse(self.seq(pos)));
        self.lay_rows(&newest_first);
        self.find_strands(&newest_first);
        self.find_bases();
        self.stand_wip(&newest_first);
        self.merges = self.find_merges();
        self.measure_spans();
        self.place_all();
        self.link_all();
        self.out
    }

    fn seq(&self, pos: usize) -> u32 {
        self.input.commits.get(pos).map_or(0, |c| c.seq)
    }

    fn is_shown(&self, lane: usize) -> bool {
        self.shown.get(lane) == Some(&true)
    }

    fn row(&self, pos: usize) -> Option<usize> {
        self.out.row_of.get(pos)?.ok()
    }

    /// The rows: the working changes, then every commit of a shown lane with its stashes above it.
    fn lay_rows(&mut self, newest_first: &[usize]) {
        let mut stashes_on: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, base) in self.stash_bases.iter().enumerate() {
            if let Some(pos) = base {
                stashes_on.entry(*pos).or_default().push(i);
            }
        }
        let mut rows = Vec::with_capacity(newest_first.len() + 1);
        if self.is_shown(self.input.wip_lane) {
            rows.push(Row::Wip);
        }
        let mut row_of = vec![Err(0); self.input.commits.len()];
        for &pos in newest_first {
            let Some(c) = self.input.commits.get(pos) else {
                continue;
            };
            let shown = self.is_shown(c.lane);
            if shown {
                for &i in stashes_on.get(&pos).map_or(&[][..], Vec::as_slice) {
                    if let Some(row) = self.stash_rows.get_mut(i) {
                        *row = Some(rows.len());
                    }
                    rows.push(Row::Stash(i));
                }
            }
            if let Some(row) = row_of.get_mut(pos) {
                *row = if shown {
                    Ok(rows.len())
                } else {
                    Err(rows.len())
                };
            }
            if shown {
                rows.push(Row::Commit(pos));
            }
        }
        self.out.rows = rows;
        self.out.row_of = row_of;
    }

    /// Splits every lane into its strands, also the hidden ones: the keys walk them too.
    fn find_strands(&mut self, newest_first: &[usize]) {
        let mut strand_of: Vec<Option<(usize, usize)>> = vec![None; self.input.commits.len()];
        for &tip in newest_first {
            let start = self.out.members.len();
            let strand = self.out.strands.len();
            let mut next = Some(tip);
            while let Some(pos) = next {
                let (Some(c), Some(seat)) = (self.input.commits.get(pos), strand_of.get_mut(pos))
                else {
                    break;
                };
                if seat.is_some() {
                    break;
                }
                *seat = Some((strand, self.out.members.len() - start));
                self.out.members.push(pos);
                next = c
                    .parents
                    .first()
                    .and_then(|p| self.out.position(p))
                    .filter(|&p| {
                        self.input
                            .commits
                            .get(p)
                            .is_some_and(|parent| parent.lane == c.lane && parent.seq < c.seq)
                    });
            }
            let members = start..self.out.members.len();
            if !members.is_empty() {
                self.out.strands.push(Strand {
                    lane: self.input.commits.get(tip).map_or(0, |c| c.lane),
                    members,
                    column: None,
                    hidden_base: None,
                });
            }
        }
        self.out.strand_of = strand_of
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect();
    }

    /// Finds the commit each strand left from.
    fn find_bases(&mut self) {
        let folded: HashMap<&str, &Commit> = self
            .input
            .folds
            .iter()
            .flat_map(|f| f.commits.iter())
            .map(|c| (c.id.as_str(), c))
            .collect();
        let base_of = |strand: &Strand| {
            let oldest = self.out.commits_of(strand).last().copied();
            let Some(oldest) = oldest.and_then(|pos| self.input.commits.get(pos)) else {
                return Base::None;
            };
            let mut child = oldest;
            // A parent inside folded work: the line goes on to the first commit that is drawn.
            loop {
                let Some(parent) = child.parents.first() else {
                    return Base::None;
                };
                if let Some(pos) = self.out.position(parent) {
                    // A broken history: a parent newer than its child.
                    if self.seq(pos) >= oldest.seq {
                        return Base::None;
                    }
                    return self.base_at(pos);
                }
                match folded.get(parent.as_str()) {
                    Some(c) if c.id != child.id => child = c,
                    _ => return Base::NotLoaded,
                }
            }
        };
        self.bases = self.out.strands.iter().map(base_of).collect();
    }

    /// The base of what hangs on the commit at `pos`.
    fn base_at(&self, pos: usize) -> Base {
        match self.out.row_of.get(pos) {
            Some(Ok(_)) => Base::Commit(pos),
            Some(Err(row)) => Base::Hidden {
                pos,
                above: row.saturating_sub(1),
            },
            None => Base::None,
        }
    }

    /// Finds the strand under the working changes. HEAD's lane may have no commits: a new branch
    /// on a commit that another lane holds, a repository without commits. It then gets a strand
    /// of its own that hangs on HEAD's commit.
    fn stand_wip(&mut self, newest_first: &[usize]) {
        let lane = self.input.wip_lane;
        if !self.is_shown(lane) {
            return;
        }
        // Strands are found from the newest commit down, so the lane's first one holds its tip.
        if let Some(strand) = self.out.strands.iter().position(|s| s.lane == lane) {
            self.out.wip_strand = Some(strand);
            return;
        }
        let commits = self.input.commits;
        let head = self.input.head.and_then(|head| {
            self.out.position(head).or_else(|| {
                // A detached HEAD is known by its short id.
                newest_first
                    .iter()
                    .copied()
                    .find(|&pos| commits.get(pos).is_some_and(|c| c.id.starts_with(head)))
            })
        });
        let base = match (head, self.input.head) {
            (Some(pos), _) => self.base_at(pos),
            (None, Some(_)) => Base::NotLoaded,
            (None, None) => Base::None,
        };
        self.out.wip_base = head;
        self.out.wip_strand = Some(self.out.strands.len());
        let end = self.out.members.len();
        self.out.strands.push(Strand {
            lane,
            members: end..end,
            column: None,
            hidden_base: None,
        });
        self.bases.push(base);
    }

    /// The rows of every strand.
    fn measure_spans(&mut self) {
        let span_of = |(i, strand): (usize, &Strand)| {
            let members = self.out.commits_of(strand);
            let row = |pos: Option<&usize>| pos.and_then(|&pos| self.row(pos)).unwrap_or(0);
            let top = if self.out.wip_strand == Some(i) {
                0
            } else {
                row(members.first())
            };
            let bottom = match self.bases.get(i) {
                Some(Base::Commit(pos)) => row(Some(pos)),
                Some(Base::Hidden { above, .. }) => *above,
                Some(Base::NotLoaded) => OPEN,
                Some(Base::None) | None => row(members.last()),
            };
            (top, bottom)
        };
        let mut spans: Vec<(usize, usize)> =
            self.out.strands.iter().enumerate().map(span_of).collect();
        // A merge brings a branch in from the row below the merge.
        for merge in self.merges.iter().filter(|m| m.parent_row <= m.tip_row) {
            if let Some((top, _)) = spans.get_mut(merge.strand) {
                *top = (*top).min(merge.row + 1);
            }
            let highest = self.brought_in.entry(merge.strand).or_insert(merge.row);
            *highest = merge.row.min(*highest);
        }
        self.spans = spans;
    }

    /// Every link from a merge commit to a commit of another strand that it brought in, when both
    /// are drawn.
    fn find_merges(&self) -> Vec<MergeIn> {
        let mut out = Vec::new();
        for (child, c) in self.input.commits.iter().enumerate() {
            let Some(row) = self.row(child) else {
                continue;
            };
            for id in c.parents.iter().skip(1) {
                let Some(parent) = self.out.position(id) else {
                    continue;
                };
                let seat = |pos: usize| self.out.strand_of.get(pos).map_or(0, |s| s.0);
                let strand = seat(parent);
                let tip = self.out.strands.get(strand).and_then(|s| {
                    let tip = self.out.commits_of(s).first()?;
                    self.row(*tip)
                });
                if let (Some(parent_row), Some(tip_row)) = (self.row(parent), tip)
                    && parent_row > row
                    && strand != seat(child)
                {
                    out.push(MergeIn {
                        child,
                        parent,
                        row,
                        parent_row,
                        strand,
                        tip_row,
                        detour: None,
                    });
                }
            }
        }
        out
    }

    /// Gives every shown strand and every stash its column.
    fn place_all(&mut self) {
        // The key: main lines by lane, HEAD's lane, the others by the row of their newest commit;
        // a detour by the commit it goes to, a stash right after the commit it was made on.
        let mut order: Vec<((usize, usize, usize), Taker)> = Vec::new();
        for (i, strand) in self.out.strands.iter().enumerate() {
            if !self.is_shown(strand.lane) {
                continue;
            }
            let lane = self.input.lanes.get(strand.lane);
            let key = if lane.is_some_and(|l| is_main_line(l) && !l.past_first_page) {
                (0, strand.lane, i)
            } else if self.out.wip_strand == Some(i) {
                (1, 0, 0)
            } else {
                let tip = self.out.commits_of(strand).first();
                (2, tip.and_then(|&pos| self.row(pos)).unwrap_or(0), 0)
            };
            order.push((key, Taker::Strand(i)));
        }
        for (i, merge) in self.merges.iter().enumerate() {
            if merge.row < merge.tip_row && merge.tip_row < merge.parent_row {
                order.push(((2, merge.parent_row, 1 + i), Taker::Detour(i)));
            }
        }
        for (i, base) in self.stash_bases.iter().enumerate() {
            if let Some(row) = base.and_then(|pos| self.row(pos)) {
                order.push(((2, row, 1 + self.merges.len() + i), Taker::Stash(i)));
            }
        }
        order.sort_by_key(|(key, _)| *key);
        self.out.stash_columns = vec![None; self.stash_rows.len()];
        for (_, taker) in order {
            match taker {
                Taker::Strand(i) => self.place_strand(i),
                Taker::Detour(i) => self.place_detour(i),
                Taker::Stash(i) => self.place_stash(i),
            }
        }
        self.out.columns = std::mem::take(&mut self.columns)
            .into_iter()
            .map(|spans| spans.into_values().collect())
            .collect();
    }

    /// The span of `column` that meets the rows `top..=bottom`, the lowest if there are several.
    fn meets(&self, column: usize, top: usize, bottom: usize) -> Option<Span> {
        let spans = self.columns.get(column)?;
        // Spans do not overlap, so the last one that starts early enough reaches furthest.
        let (_, span) = spans.range(..=bottom).next_back()?;
        (span.bottom >= top).then_some(*span)
    }

    fn place_strand(&mut self, i: usize) {
        let (Some(&(top, bottom)), Some(strand)) = (self.spans.get(i), self.out.strands.get(i))
        else {
            return;
        };
        let bends = matches!(self.bases.get(i), Some(Base::Commit(_)));
        let column = self.take_column(Span {
            top,
            bottom,
            last: if bends {
                bottom.saturating_sub(1).max(top)
            } else {
                bottom
            },
            lane: strand.lane,
            holds: Holder::Strand(i),
        });
        let hidden_base = match self.bases.get(i) {
            Some(Base::Hidden { pos, .. }) => Some(*pos),
            _ => None,
        };
        if let Some(strand) = self.out.strands.get_mut(i) {
            strand.column = Some(column);
            strand.hidden_base = hidden_base;
        }
    }

    fn place_detour(&mut self, i: usize) {
        let Some(&merge) = self.merges.get(i) else {
            return;
        };
        let lane = self.out.strands.get(merge.strand).map_or(0, |s| s.lane);
        let column = self.take_column(Span {
            top: merge.row + 1,
            bottom: merge.parent_row,
            last: merge.parent_row - 1,
            lane,
            holds: Holder::Detour(merge.strand),
        });
        if let Some(merge) = self.merges.get_mut(i) {
            merge.detour = Some(column);
        }
    }

    /// Puts `span` into the leftmost column where it is free, and returns the column.
    fn take_column(&mut self, mut span: Span) -> usize {
        let Span {
            top, bottom, lane, ..
        } = span;
        let shared = self
            .input
            .lanes
            .get(lane)
            .is_some_and(|l| matches!(l.kind, Some(LaneKind::Merged | LaneKind::Overflow)));
        let count = self.columns.len();
        let free = (0..count).find(|&c| self.meets(c, top, bottom).is_none());
        let column = match free {
            Some(c) => c,
            None if shared && count >= SHARED_COLUMNS => (0..count)
                .find(|&c| self.only_meets(c, top, bottom, lane))
                .unwrap_or(count),
            None => count,
        };
        if column == count {
            self.columns.push(BTreeMap::new());
        }
        // Joining a column makes one span of all it meets there.
        while let Some(met) = self.meets(column, span.top, span.bottom) {
            if let Some(spans) = self.columns.get_mut(column) {
                spans.remove(&met.top);
            }
            span.top = span.top.min(met.top);
            span.bottom = span.bottom.max(met.bottom);
            span.last = span.last.max(met.last);
            span.holds = met.holds;
        }
        if let Some(spans) = self.columns.get_mut(column) {
            spans.insert(span.top, span);
        }
        column
    }

    /// Whether everything `column` holds in the rows `top..=bottom` belongs to `lane`.
    fn only_meets(&self, column: usize, top: usize, bottom: usize, lane: usize) -> bool {
        self.columns.get(column).is_some_and(|spans| {
            spans
                .range(..=bottom)
                .rev()
                .map(|(_, span)| span)
                .take_while(|span| span.bottom >= top)
                .all(|span| span.lane == lane && span.holds != Holder::Stash)
        })
    }

    /// The free column nearest to the stash's commit, the right one of two.
    fn place_stash(&mut self, i: usize) {
        let row = self.stash_rows.get(i).copied().flatten();
        let base = self.stash_bases.get(i).copied().flatten();
        let (Some(top), Some(pos)) = (row, base) else {
            return;
        };
        let Some(at) = self.out.place(pos) else {
            return;
        };
        let count = self.columns.len();
        let bottom_in = |c: usize| if c == at.column { at.row - 1 } else { at.row };
        let column = (0..=count)
            .filter(|&c| self.meets(c, top, bottom_in(c)).is_none())
            .min_by_key(|&c| (c.abs_diff(at.column), Reverse(c)))
            .unwrap_or(count);
        if column == count {
            self.columns.push(BTreeMap::new());
        }
        let span = Span {
            top,
            bottom: bottom_in(column),
            last: at.row - 1,
            lane: self.input.commits.get(pos).map_or(0, |c| c.lane),
            holds: Holder::Stash,
        };
        if let Some(spans) = self.columns.get_mut(column) {
            spans.insert(top, span);
        }
        if let Some(seat) = self.out.stash_columns.get_mut(i) {
            *seat = Some(column);
        }
    }

    /// Every line, and the tree that finds those on screen.
    fn link_all(&mut self) {
        let mut links = self.strand_links();
        links.extend(self.merge_links());
        links.extend(self.stash_links());
        links.sort_by_key(|l| l.from.row);
        let leaves = links.len().next_power_of_two();
        let mut reach = vec![0; leaves * 2];
        for (k, link) in links.iter().enumerate() {
            reach[leaves + k] = link.to.row;
        }
        for node in (1..leaves).rev() {
            reach[node] = reach[node * 2].max(reach[node * 2 + 1]);
        }
        self.out.links = links;
        self.out.reach = reach;
    }

    /// The lines of the branches themselves, with the working changes' own.
    fn strand_links(&self) -> Vec<Link> {
        let end = self.out.rows.len().saturating_sub(1);
        let mut links = Vec::new();
        for (i, strand) in self.out.strands.iter().enumerate() {
            let Some(column) = strand.column else {
                continue;
            };
            let lane = strand.lane;
            let members = self.out.commits_of(strand);
            let base = self.bases.get(i).copied().unwrap_or(Base::None);
            let bottom = if let Base::Hidden { above, .. } = base {
                above
            } else {
                end
            };
            let mut add = |kind, child: Option<usize>, parent: Option<usize>| {
                let place = |pos: Option<usize>, row| {
                    pos.and_then(|pos| self.out.place(pos))
                        .unwrap_or(Place { row, column })
                };
                let to = place(parent, bottom);
                links.push(Link {
                    kind,
                    lane,
                    child,
                    parent,
                    from: place(child, 0),
                    to,
                    column,
                    joins: to.row,
                });
            };
            if self.out.wip_strand == Some(i) {
                match (members.first(), base) {
                    (Some(&pos), _) | (None, Base::Commit(pos)) => {
                        add(LinkKind::Wip, None, Some(pos));
                    }
                    (None, Base::Hidden { .. } | Base::NotLoaded) => {
                        add(LinkKind::Wip, None, None);
                    }
                    (None, Base::None) => {}
                }
            }
            for (&child, &parent) in members.iter().zip(members.iter().skip(1)) {
                add(LinkKind::Branch, Some(child), Some(parent));
            }
            if let Some(&oldest) = members.last() {
                match base {
                    Base::Commit(pos) => add(LinkKind::Start, Some(oldest), Some(pos)),
                    Base::Hidden { .. } => add(LinkKind::Hidden, Some(oldest), None),
                    Base::NotLoaded => add(LinkKind::Open, Some(oldest), None),
                    Base::None => {}
                }
            }
        }
        links
    }

    /// The lines from the merges to the work they brought in.
    fn merge_links(&self) -> Vec<Link> {
        let link_of = |merge: &MergeIn| {
            let (from, to) = (self.out.place(merge.child)?, self.out.place(merge.parent)?);
            let below = merge.row + 1;
            // The highest merge above a branch draws the way down to its newest commit; the
            // others meet a line that is there. The dashed line of the working changes is no such
            // line: what is merged is drawn over it.
            let highest = self.brought_in.get(&merge.strand) == Some(&merge.row);
            let joins = match merge.detour {
                Some(_) => to.row,
                None if highest => merge.tip_row.max(below),
                None => below,
            };
            Some(Link {
                kind: LinkKind::Merge,
                lane: self.out.strands.get(merge.strand)?.lane,
                child: Some(merge.child),
                parent: Some(merge.parent),
                from,
                to,
                column: merge.detour.unwrap_or(to.column),
                joins,
            })
        };
        self.merges.iter().filter_map(link_of).collect()
    }

    fn stash_links(&self) -> Vec<Link> {
        let link_of = |(i, base): (usize, &Option<usize>)| {
            let to = self.out.place((*base)?)?;
            let from = Place {
                row: self.stash_rows.get(i).copied().flatten()?,
                column: self.out.stash_column(i)?,
            };
            Some(Link {
                kind: LinkKind::Stash,
                lane: self.input.commits.get((*base)?)?.lane,
                child: None,
                parent: *base,
                from,
                to,
                column: from.column,
                joins: to.row,
            })
        };
        self.stash_bases
            .iter()
            .enumerate()
            .filter_map(link_of)
            .collect()
    }
}

/// A merge commit and a commit it brought in from another strand.
#[derive(Debug, Clone, Copy)]
struct MergeIn {
    child: usize,
    parent: usize,
    /// The merge's row.
    row: usize,
    parent_row: usize,
    /// The strand of `parent`.
    strand: usize,
    /// The row of the strand's newest commit.
    tip_row: usize,
    /// The column of its own line, when the strand has newer commits below the merge.
    detour: Option<usize>,
}
