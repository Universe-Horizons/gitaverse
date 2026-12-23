//! Where the keys go from a commit or the working changes: the row below and above, the older and
//! newer commit of the branch, the lane beside it, the ends of the branch and of the graph.
//!
//! A stash has a row but can't be selected, so the moves step over it. A commit on a hidden lane
//! has no row: the moves start from where it would stand.

use super::{History, Holder, Row, Span};

/// What can be selected in the graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Node {
    /// The working changes.
    Wip,
    /// A commit, by its position in the commit list.
    Commit(usize),
}

impl History {
    /// The next node below `from`, whatever its branch.
    pub fn below(&self, from: Node) -> Option<Node> {
        let start = match self.row_of_node(from) {
            Ok(row) => row + 1,
            Err(row) => row,
        };
        self.rows.iter().skip(start).find_map(|r| node(*r))
    }

    /// The next node above `from`, whatever its branch.
    pub fn above(&self, from: Node) -> Option<Node> {
        let (Ok(row) | Err(row)) = self.row_of_node(from);
        self.rows.iter().take(row).rev().find_map(|r| node(*r))
    }

    /// The next older commit of the branch of `from`.
    pub fn older(&self, from: Node) -> Option<Node> {
        let (strand, next) = match from {
            Node::Wip => {
                let head = self.wip_base.map(Node::Commit);
                return self.member(self.wip_strand?, 0).or(head);
            }
            Node::Commit(pos) => {
                let (strand, i) = *self.strand_of.get(pos)?;
                (strand, i + 1)
            }
        };
        self.member(strand, next)
    }

    /// The next newer commit of the branch of `from`; above HEAD's newest commit stand the working
    /// changes.
    pub fn newer(&self, from: Node) -> Option<Node> {
        let Node::Commit(pos) = from else {
            return None;
        };
        let (strand, i) = *self.strand_of.get(pos)?;
        if let Some(newer) = i.checked_sub(1) {
            return self.member(strand, newer);
        }
        let at_head = self.wip_strand == Some(strand) || self.wip_base == Some(pos);
        (at_head && self.wip_strand.is_some()).then_some(Node::Wip)
    }

    /// The newest commit of the branch of `from`; the working changes stay where they are.
    pub fn newest_of(&self, from: Node) -> Option<Node> {
        match from {
            Node::Wip => None,
            Node::Commit(pos) => self.member(self.strand_of.get(pos)?.0, 0),
        }
    }

    /// The oldest loaded commit of the branch of `from`.
    pub fn oldest_of(&self, from: Node) -> Option<Node> {
        let strand = match from {
            Node::Wip => self.wip_strand?,
            Node::Commit(pos) => self.strand_of.get(pos)?.0,
        };
        let last = self.strands.get(strand)?.members.len().checked_sub(1);
        match last {
            Some(last) => self.member(strand, last),
            None => self.wip_base.map(Node::Commit),
        }
    }

    /// The newest commit of the graph.
    pub fn newest(&self) -> Option<Node> {
        self.below(Node::Wip)
    }

    /// The oldest loaded commit of the graph.
    pub fn oldest(&self) -> Option<Node> {
        self.rows.iter().rev().find_map(|r| node(*r))
    }

    /// The lane on the right or left of `from`, at its commit nearest in time: the nearest lane
    /// that stands beside this row, or when none does the one that comes closest to it.
    pub fn beside(&self, from: Node, right: bool) -> Option<Node> {
        let (Ok(row) | Err(row)) = self.row_of_node(from);
        let own = match from {
            Node::Wip => self.wip_place(),
            Node::Commit(pos) => self.place(pos),
        };
        let columns: Box<dyn Iterator<Item = usize>> = match (own.map(|p| p.column), right) {
            (Some(own), true) => Box::new(own + 1..self.columns.len()),
            (Some(own), false) => Box::new((0..own).rev()),
            (None, true) => Box::new(0..self.columns.len()),
            (None, false) => Box::new((0..self.columns.len()).rev()),
        };
        let (_, strand) = columns
            .filter_map(|c| self.nearest_strand(c, row))
            .min_by_key(|(gap, _)| *gap)?;
        self.nearest_member(strand, row)
    }

    /// The strand of `column` that comes closest to `row`, and how many rows are between them.
    fn nearest_strand(&self, column: usize, row: usize) -> Option<(usize, usize)> {
        let spans = self.columns.get(column)?;
        let split = spans.partition_point(|s| s.top <= row);
        let (above, below) = spans.split_at_checked(split)?;
        // Stashes and the lines of merges stand in columns too, but they are no lanes.
        let strand = |s: &Span| match s.holds {
            Holder::Strand(strand) => Some(strand),
            Holder::Detour(_) | Holder::Stash => None,
        };
        let above = above
            .iter()
            .rev()
            .find_map(|s| Some((row.saturating_sub(s.last), strand(s)?)));
        let below = below.iter().find_map(|s| Some((s.top - row, strand(s)?)));
        above.into_iter().chain(below).min_by_key(|(gap, _)| *gap)
    }

    /// The commit of `strand` nearest to `row`, the newer one of two; the working changes on a
    /// lane without commits.
    fn nearest_member(&self, strand: usize, row: usize) -> Option<Node> {
        let members = self.commits_of(self.strands.get(strand)?);
        let row_of = |pos: usize| self.row_of.get(pos)?.ok();
        let split = members.partition_point(|&pos| row_of(pos).is_some_and(|r| r <= row));
        let (newer, older) = members.split_at_checked(split)?;
        let near = [newer.last(), older.first()];
        let nearest = near
            .into_iter()
            .flatten()
            .min_by_key(|&&pos| row_of(pos).map_or(usize::MAX, |r| r.abs_diff(row)));
        Some(nearest.map_or(Node::Wip, |&pos| Node::Commit(pos)))
    }

    /// The row of `node`, or for one without a row (`Err`) the row it would push down.
    fn row_of_node(&self, node: Node) -> Result<usize, usize> {
        match node {
            Node::Wip if self.wip_strand.is_some() => Ok(0),
            Node::Wip => Err(0),
            Node::Commit(pos) => self.row_of.get(pos).copied().unwrap_or(Err(0)),
        }
    }

    fn member(&self, strand: usize, i: usize) -> Option<Node> {
        let members = self.commits_of(self.strands.get(strand)?);
        members.get(i).map(|&pos| Node::Commit(pos))
    }
}

/// What a row selects; nothing for a stash.
fn node(row: Row) -> Option<Node> {
    match row {
        Row::Wip => Some(Node::Wip),
        Row::Commit(pos) => Some(Node::Commit(pos)),
        Row::Stash(_) => None,
    }
}

#[cfg(test)]
mod tests;
