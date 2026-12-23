//! The vertical history: one row per commit, the newest on top, and beside the text one vertical
//! line per branch.
//!
//! [`History`] is computed once per change of the commits, the folds, the stashes or the hidden
//! lanes ([`AppStore::history`](crate::AppStore::history) keeps the last one). Everything a frame
//! asks of it (the rows on screen, the links that cross them, the lane at a point) is answered
//! without walking the history. [`geometry`] turns rows and columns into pixels, [`days`] says
//! what the Time column shows, [`moves`] is where the keys go.
//!
//! **Strands.** What stands in a column is a strand: commits of one lane, each the first parent
//! of the one above it. A branch is one strand. A row shared by several branches ("more
//! branches", merged work) has one strand for each of them, so each line stays its own.
//!
//! **Places.** A strand takes a column from its top down to the row of the commit it left from,
//! that row included; below it the column is free. Its top is its newest commit, the working
//! changes, or the row under a merge that brings that newest commit in from further up. A merge
//! further up that brings in an older commit of the strand gets a detour: a column for its line
//! alone, so that it does not run through the newer stars. The main lines are placed first, then
//! HEAD's lane, then the others by the row of their newest commit, each in the leftmost column
//! that is free over its whole span. Loading older commits only adds rows below: the spans above
//! keep their order and their overlaps, so no column that is already drawn changes.

pub mod days;
pub mod geometry;
pub mod moves;
mod place;

use std::collections::HashMap;
use std::ops::Range;

use crate::fold::Fold;
use crate::state::AppState;
use crate::types::{Commit, Lane, Stash};

/// What a row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Row {
    /// The working changes: always the first row.
    Wip,
    /// A stash, by its index into [`AppState::stashes`].
    Stash(usize),
    /// A commit, by its position in [`AppState::commits`].
    Commit(usize),
}

/// Where a star stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Place {
    /// The row, 0 on top.
    pub row: usize,
    /// The column, 0 at the left.
    pub column: usize,
}

/// How a link runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LinkKind {
    /// Straight down between two commits of a branch.
    Branch,
    /// From a branch's oldest commit down its own column, bending into the commit it left from
    /// in the last row.
    Start,
    /// From a merge, bending into the column of the work it brought in, then down to it.
    Merge,
    /// From a branch's oldest commit down to the last row, when the commit it left from is not
    /// loaded.
    Open,
    /// From a branch's oldest commit down to where the commit it left from would stand, which is
    /// on a hidden lane. It fades out there.
    Hidden,
    /// Dashed: from the working changes to HEAD's commit.
    Wip,
    /// Dashed: from a stash to the commit it was made on, or to the merge that holds it.
    Stash,
}

/// A line of the graph, from the upper star to the lower one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Link {
    /// How it runs.
    pub kind: LinkKind,
    /// The lane whose colour it takes: the child's, or for a merge the merged branch's.
    pub lane: usize,
    /// The commit at its upper end; `None` for the working changes and a stash.
    pub child: Option<usize>,
    /// The commit at its lower end; `None` when it is hidden or not loaded.
    pub parent: Option<usize>,
    /// The upper end.
    pub from: Place,
    /// The lower end.
    pub to: Place,
    /// The column it runs down in: that of its upper end, of its lower end, or for some merges
    /// one of its own. It bends in its first row to get there and in its last row to leave.
    pub column: usize,
    /// The row where a merge's link meets a line of the merged branch that is drawn anyway. Below
    /// it only a highlighted link needs drawing. The lower end's row for every other link.
    pub joins: usize,
}

/// A lane in one of its rows ([`History::lane_at`], [`History::lanes_from_above`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Standing {
    /// The lane.
    pub lane: usize,
    /// Its column.
    pub column: usize,
    /// The newest commit of the branch in this column; `None` for HEAD's lane without commits of
    /// its own.
    pub newest: Option<usize>,
    /// The commit the branch left from, when that is on a hidden lane.
    pub hidden_base: Option<usize>,
}

/// What [`History::new`] lays out.
#[derive(Debug, Clone, Copy)]
pub struct HistoryInput<'a> {
    /// The loaded commits, in any order; [`Commit::seq`] is their place in time.
    pub commits: &'a [Commit],
    /// Work folded into its merge commits.
    pub folds: &'a [Fold],
    /// The lanes.
    pub lanes: &'a [Lane],
    /// The lanes the graph shows ([`AppState::visible_lanes`]).
    pub visible: &'a [usize],
    /// The lane that carries the working changes ([`AppState::wip_lane`]).
    pub wip_lane: usize,
    /// The commit HEAD points at, when it is known. Only read when HEAD's lane has no commits.
    pub head: Option<&'a str>,
    /// The stashes, newest first.
    pub stashes: &'a [Stash],
}

/// Commits of one lane, each the first parent of the one above it.
#[derive(Debug, Clone)]
struct Strand {
    lane: usize,
    /// Its commits in [`History::members`], newest first; empty for HEAD's lane without commits.
    members: Range<usize>,
    /// `None` on a hidden lane.
    column: Option<usize>,
    /// See [`Standing::hidden_base`].
    hidden_base: Option<usize>,
}

/// The rows a strand or a stash takes in a column, both ends included.
#[derive(Debug, Clone, Copy)]
struct Span {
    top: usize,
    bottom: usize,
    /// The last row where its line stands in the column: the row above `bottom` when it bends
    /// into another column there.
    last: usize,
    lane: usize,
    holds: Holder,
}

/// What stands in a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holder {
    Strand(usize),
    /// A merge's line to an older commit of this strand.
    Detour(usize),
    Stash,
}

/// The rows, columns and links of one history (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct History {
    rows: Vec<Row>,
    ids: HashMap<String, usize>,
    /// Per commit: its row, or for one without a row (`Err`) the row it would push down.
    row_of: Vec<Result<usize, usize>>,
    strands: Vec<Strand>,
    /// Per commit: its strand and its index in the strand.
    strand_of: Vec<(usize, usize)>,
    /// The commits of every strand, strand after strand.
    members: Vec<usize>,
    /// Per column: its spans, from top to bottom. They never overlap.
    columns: Vec<Vec<Span>>,
    stash_columns: Vec<Option<usize>>,
    /// The strand under the working changes, when they have a row.
    wip_strand: Option<usize>,
    /// The commit HEAD points at, when its lane has no commits of its own.
    wip_base: Option<usize>,
    /// Sorted by upper row.
    links: Vec<Link>,
    /// A tree over `links`: the lowest row each block of links reaches.
    reach: Vec<usize>,
}

impl History {
    /// The history of what `s` shows.
    pub fn of(s: &AppState) -> Self {
        Self::new(HistoryInput {
            commits: &s.commits,
            folds: &s.folds,
            lanes: &s.lanes,
            visible: &s.visible_lanes(),
            wip_lane: s.wip_lane(),
            head: s.head_commit_id(),
            stashes: &s.stashes,
        })
    }

    /// Lays out `input`.
    pub fn new(input: HistoryInput<'_>) -> Self {
        place::Builder::new(input).build()
    }

    /// The rows, from top to bottom.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The position of commit `id` in the commit list.
    pub fn position(&self, id: &str) -> Option<usize> {
        self.ids.get(id).copied()
    }

    /// Where the star of the commit at `pos` stands; `None` on a hidden lane.
    pub fn place(&self, pos: usize) -> Option<Place> {
        let row = self.row_of.get(pos)?.ok()?;
        let (strand, _) = *self.strand_of.get(pos)?;
        let column = self.strands.get(strand)?.column?;
        Some(Place { row, column })
    }

    /// Where the working changes stand; `None` when HEAD's lane is hidden.
    pub fn wip_place(&self) -> Option<Place> {
        let column = self.strands.get(self.wip_strand?)?.column?;
        Some(Place { row: 0, column })
    }

    /// The column of stash `i`; `None` when the commit it was made on has no row, nor the merge
    /// that holds it.
    pub fn stash_column(&self, i: usize) -> Option<usize> {
        self.stash_columns.get(i).copied().flatten()
    }

    /// How many columns the whole loaded history needs.
    pub fn columns(&self) -> usize {
        self.columns.len()
    }

    /// The links that cross the rows `first..=last`, by upper row.
    pub fn links_in(&self, first: usize, last: usize) -> Vec<&Link> {
        let started = self.links.partition_point(|l| l.from.row <= last);
        let mut out = Vec::new();
        self.collect_links(1, 0, self.reach.len() / 2, started, first, &mut out);
        out
    }

    /// Adds the links below tree node `node` (which covers `links[lo..lo + width]`) that are
    /// among the first `started` and reach down to row `first`.
    fn collect_links<'a>(
        &'a self,
        node: usize,
        lo: usize,
        width: usize,
        started: usize,
        first: usize,
        out: &mut Vec<&'a Link>,
    ) {
        if lo >= started || self.reach.get(node).is_none_or(|&r| r < first) {
            return;
        }
        if width == 1 {
            out.extend(self.links.get(lo));
            return;
        }
        let half = width / 2;
        self.collect_links(node * 2, lo, half, started, first, out);
        self.collect_links(node * 2 + 1, lo + half, half, started, first, out);
    }

    /// The lane whose line or star stands in `column` at `row`.
    pub fn lane_at(&self, column: usize, row: usize) -> Option<Standing> {
        let spans = self.columns.get(column)?;
        let span = spans.get(spans.partition_point(|s| s.top <= row).checked_sub(1)?)?;
        if span.last < row {
            return None;
        }
        self.standing(column, span)
    }

    /// The lanes in row `row` that come from above it, from left to right: with the first row on
    /// screen, the lines whose names have scrolled away.
    pub fn lanes_from_above(&self, row: usize) -> Vec<Standing> {
        let above = |column| {
            let spans: &Vec<Span> = self.columns.get(column)?;
            let span = spans.get(spans.partition_point(|s| s.top < row).checked_sub(1)?)?;
            if span.last < row {
                return None;
            }
            self.standing(column, span)
        };
        (0..self.columns.len()).filter_map(above).collect()
    }

    fn standing(&self, column: usize, span: &Span) -> Option<Standing> {
        let (Holder::Strand(strand) | Holder::Detour(strand)) = span.holds else {
            return None;
        };
        let strand = self.strands.get(strand)?;
        Some(Standing {
            lane: strand.lane,
            column,
            newest: self.commits_of(strand).first().copied(),
            hidden_base: strand.hidden_base,
        })
    }

    /// The commits of `strand`, newest first.
    fn commits_of(&self, strand: &Strand) -> &[usize] {
        self.members.get(strand.members.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests;
