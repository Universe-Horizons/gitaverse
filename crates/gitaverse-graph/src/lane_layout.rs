//! Incremental, time-sliced lane layout. Port of `graph/lane-layout.ts`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_domain::Oid;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Message, Result, TimerSource, YieldEvery,
};
use serde::{Deserialize, Serialize};

use crate::commit_graph_store::GraphStoreView;
use crate::typed::{NO_ROW, idx, row32};

/// Layout strategy options (Strategy pattern): how lanes are assigned to columns.
///
/// - `compact: false`: a line keeps its column for its whole life; a new line takes the leftmost
///   free column.
/// - `compact: true`: additionally, gaps left by finished lines are closed after every row, so
///   the graph is exactly as wide as the number of live lines (narrower, more diagonals).
/// - `pinned_branch_tip`: column 0 is reserved for the first-parent chain of this commit (the
///   pinned branch); no other line ever uses it.
/// - `max_lanes`: columns at or beyond `max_lanes - 1` are reported as `max_lanes - 1` (an
///   overflow column the UI draws as a bundle). Lane bookkeeping is unaffected. At most 65 536
///   lanes are reported; 0 counts as 1.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaneLayoutOptions {
    /// Close gaps after every row.
    pub compact: bool,
    /// Reserve column 0 for the first-parent chain of this commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_branch_tip: Option<Oid>,
    /// Number of columns reported before the overflow column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_lanes: Option<u32>,
}

/// Edge kinds: a first-parent line, or a line from a merge to one of its other parents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EdgeKind {
    /// A line to a first parent.
    Parent,
    /// A line from a merge to one of its other parents.
    Merge,
}

/// Every edge kind, in the TS order (TS `edgeKinds`).
pub const EDGE_KINDS: [EdgeKind; 2] = [EdgeKind::Parent, EdgeKind::Merge];

/// Number of `u32` words per packed edge in [`LaneRows::edges`].
pub const EDGE_WORDS: usize = 2;

/// `to_row` of an edge whose target commit is not loaded.
pub const UNLOADED_ROW: u32 = NO_ROW;

/// The laid-out rows, columnar (views into the layout).
///
/// - `lane[r]`, `color[r]`: column and colour id of the commit at row `r`. Colour ids are small
///   integers stable along a line; the UI maps them to a palette.
/// - `edge_offsets`: CSR offsets in edges; the edges of row `r` are `edge_offsets[r] ..
///   edge_offsets[r + 1]`.
/// - `edges`: [`EDGE_WORDS`] words per edge, the tuple `(from_lane, to_lane, to_row, kind)`
///   packed as `from_lane | to_lane << 16` and `to_row | kind_bit << 31` (an unloaded `to_row`
///   is `0x7FFF_FFFF`); decode with [`read_edge`] / [`row_edges`].
///
/// An edge of row `r` is the segment of one line between row `r` and row `r + 1`: it leaves
/// column `from_lane` at row `r` and reaches column `to_lane` at row `r + 1`. `to_row` is the row
/// of the commit the line leads to (the parent), [`UNLOADED_ROW`] while it is not loaded. A line
/// from a commit to a parent at row `q` is the chain of edges of rows `r .. q - 1` with the same
/// `to_row`; it ends in the parent's column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneRows<'a> {
    /// Column of each row's commit.
    pub lane: &'a [u16],
    /// Colour id of each row's commit.
    pub color: &'a [u16],
    /// CSR offsets (in edges) of each row's edges, `lane.len() + 1` entries.
    pub edge_offsets: &'a [u32],
    /// Packed edges, [`EDGE_WORDS`] words each.
    pub edges: &'a [u32],
}

impl LaneRows<'_> {
    /// Number of laid-out rows.
    pub fn len(&self) -> usize {
        self.lane.len()
    }

    /// Whether no row is laid out.
    pub fn is_empty(&self) -> bool {
        self.lane.is_empty()
    }

    /// An owned copy.
    pub fn to_owned_rows(&self) -> OwnedLaneRows {
        OwnedLaneRows {
            lane: self.lane.to_vec(),
            color: self.color.to_vec(),
            edge_offsets: self.edge_offsets.to_vec(),
            edges: self.edges.to_vec(),
        }
    }
}

/// An owned copy of [`LaneRows`] (to keep rows across layout mutations or send them elsewhere).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedLaneRows {
    /// Column of each row's commit.
    pub lane: Vec<u16>,
    /// Colour id of each row's commit.
    pub color: Vec<u16>,
    /// CSR offsets (in edges) of each row's edges.
    pub edge_offsets: Vec<u32>,
    /// Packed edges.
    pub edges: Vec<u32>,
}

impl OwnedLaneRows {
    /// A view of the rows.
    pub fn as_rows(&self) -> LaneRows<'_> {
        LaneRows {
            lane: &self.lane,
            color: &self.color,
            edge_offsets: &self.edge_offsets,
            edges: &self.edges,
        }
    }
}

/// One decoded edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    /// Column the line leaves at row `r`.
    pub from_lane: u16,
    /// Column the line reaches at row `r + 1`.
    pub to_lane: u16,
    /// Row of the commit the line leads to, [`UNLOADED_ROW`] while it is not loaded.
    pub to_row: u32,
    /// First-parent or merge line.
    pub kind: EdgeKind,
}

const ROW_MASK: u32 = 0x7fff_ffff;
const KIND_BIT: u32 = 0x8000_0000;
const MAX_COLUMN: usize = 0xffff;
const CHECKPOINT_INTERVAL: usize = 256;
const SLICE: Duration = Duration::from_millis(8);

/// Decodes edge number `e` (an index in edges, not in words); `None` past the end.
pub fn read_edge(edges: &[u32], e: usize) -> Option<Edge> {
    let w0 = *edges.get(e * EDGE_WORDS)?;
    let w1 = *edges.get(e * EDGE_WORDS + 1)?;
    let row = w1 & ROW_MASK;
    Some(Edge {
        from_lane: u16::try_from(w0 & 0xffff).unwrap_or(u16::MAX),
        to_lane: u16::try_from(w0 >> 16).unwrap_or(u16::MAX),
        to_row: if row == ROW_MASK { UNLOADED_ROW } else { row },
        kind: if w1 & KIND_BIT == 0 {
            EdgeKind::Parent
        } else {
            EdgeKind::Merge
        },
    })
}

/// The decoded edges of row `r` (empty when `r` is not laid out).
pub fn row_edges(rows: &LaneRows<'_>, r: usize) -> Vec<Edge> {
    if r >= rows.lane.len() {
        return Vec::new();
    }
    let from = rows.edge_offsets.get(r).copied().map_or(0, idx);
    let to = rows.edge_offsets.get(r + 1).copied().map_or(0, idx);
    (from..to)
        .filter_map(|e| read_edge(rows.edges, e))
        .collect()
}

/// What a live line waits for: a loaded row, or the OID of a parent not loaded yet.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum LineKey {
    Row(usize),
    Pending(Oid),
}

#[derive(Debug, Clone)]
struct Line {
    id: u32,
    /// Column at the next row (after this row's compaction).
    col: usize,
    /// Column where this line leaves the current row (its column, or the commit's if new).
    from_col: usize,
    color: usize,
    key: LineKey,
    merge: bool,
    pinned: bool,
}

#[derive(Debug, Clone)]
struct Checkpoint {
    row: usize,
    lines: Vec<Line>,
}

fn bad_range(from: usize, to: usize, length: usize) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "error.graph.layoutRange",
            "Invalid layout range {from}..{to} for {length} rows.",
        )
        .with_param("from", from)
        .with_param("to", to)
        .with_param("length", length),
    )
}

/// Lowest value `>= base` that `used` does not yield.
fn lowest_free(base: usize, used: impl Iterator<Item = usize>, live: usize) -> usize {
    let mut taken = vec![false; live + 1];
    for v in used {
        if v >= base
            && let Some(t) = taken.get_mut(v - base)
        {
            *t = true;
        }
    }
    base + taken.iter().position(|t| !t).unwrap_or(live)
}

/// Incremental, time-sliced lane layout over a [`GraphStoreView`].
///
/// Rows are laid out top to bottom once and kept: [`extend`](Self::extend) lays out whatever
/// part of `[0, to)` is not done yet, yielding to the executor every ~8 ms of clock time, and
/// checks the caller's cancellation at every yield. Laying out `[0, n)` in any number of
/// `extend` calls gives exactly the rows of one call, also when the store grows by `append` in
/// between (lines to parents that were not loaded are re-targeted when they load).
///
/// The store is passed to every `extend` (the layout does not own it), so the owner can append
/// between calls. The layout detects a `prepend` (row 0 changed) and starts over; callers that
/// change the store in other ways call [`invalidate_from`](Self::invalidate_from). `extend`
/// takes `&mut self`, so calls cannot overlap.
pub struct LaneLayout {
    clock: Arc<dyn TimerSource>,
    compact: bool,
    pinned_tip: Option<Oid>,
    max_column: usize,
    base: usize,

    laid_out: usize,
    lane: Vec<u16>,
    color: Vec<u16>,
    edge_offsets: Vec<u32>,
    edges: Vec<u32>,

    lines: Vec<Line>,
    by_key: HashMap<LineKey, Vec<u32>>,
    /// Edge word indices whose `to_row` waits for a pending OID.
    pending_edges: HashMap<Oid, Vec<usize>>,
    checkpoints: Vec<Checkpoint>,
    pinned_row: Option<usize>,
    first_oid: Option<Oid>,
    /// The last laid-out row was the store's last row, so its edges did not see the next one.
    open_frontier: bool,
    next_id: u32,
}

impl std::fmt::Debug for LaneLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaneLayout")
            .field("compact", &self.compact)
            .field("pinned_tip", &self.pinned_tip)
            .field("max_column", &self.max_column)
            .field("laid_out", &self.laid_out)
            .field("lines", &self.lines.len())
            .finish_non_exhaustive()
    }
}

impl LaneLayout {
    /// A layout with `opts`, time-sliced on `clock`.
    pub fn new(opts: LaneLayoutOptions, clock: Arc<dyn TimerSource>) -> Self {
        let max = opts
            .max_lanes
            .map_or(MAX_COLUMN + 1, |m| usize::try_from(m).unwrap_or(usize::MAX));
        let base = usize::from(opts.pinned_branch_tip.is_some());
        Self {
            clock,
            compact: opts.compact,
            pinned_tip: opts.pinned_branch_tip,
            max_column: max.clamp(1, MAX_COLUMN + 1) - 1,
            base,
            laid_out: 0,
            lane: Vec::with_capacity(256),
            color: Vec::with_capacity(256),
            edge_offsets: vec![0],
            edges: Vec::with_capacity(1024),
            lines: Vec::new(),
            by_key: HashMap::new(),
            pending_edges: HashMap::new(),
            checkpoints: Vec::new(),
            pinned_row: None,
            first_oid: None,
            open_frontier: false,
            next_id: 0,
        }
    }

    /// Number of rows laid out so far.
    pub fn len(&self) -> usize {
        self.laid_out
    }

    /// Whether no row is laid out.
    pub fn is_empty(&self) -> bool {
        self.laid_out == 0
    }

    /// Views of every row laid out so far.
    pub fn rows(&self) -> LaneRows<'_> {
        LaneRows {
            lane: &self.lane,
            color: &self.color,
            edge_offsets: &self.edge_offsets,
            edges: &self.edges,
        }
    }

    /// Lays out rows up to `to` of `store` (rows before `from` are laid out too if they are not
    /// yet; the layout is sequential) and returns all laid-out rows (at least `[0, to)`).
    ///
    /// # Errors
    ///
    /// - `InvalidArgument` unless `from <= to <= store.len()`.
    /// - `Cancelled` (or `Timeout`, from the token's reason) when `opts.cancel` is cancelled,
    ///   checked on entry and at every yield; `Timeout` when `opts.timeout` of clock time passes
    ///   first. Rows finished before that stay laid out.
    /// - `Internal` when the store reports a defect; the layout then forgets the row it was on.
    pub async fn extend<S>(
        &mut self,
        store: &S,
        from: usize,
        to: usize,
        opts: &CallOptions,
    ) -> Result<LaneRows<'_>>
    where
        S: GraphStoreView + ?Sized,
    {
        if from > to || to > store.len() {
            return Err(bad_range(from, to, store.len()));
        }
        // The timeout runs on the injected clock and is linked with the caller's token; the
        // timer and the link are released when the call ends, whatever way it ends.
        let clock = Arc::clone(&self.clock);
        let timeout = opts
            .timeout
            .map(|t| CancellationToken::with_timeout(&*clock, t));
        let linked = timeout
            .as_ref()
            .map(|t| CancellationToken::linked(&[&opts.cancel, t.token()]));
        let cancel: &CancellationToken = linked.as_ref().map_or(&opts.cancel, |l| l.token());
        cancel.check()?;
        self.sync(store)?;
        let mut slicer = YieldEvery::new(SLICE, &*clock);
        while self.laid_out < to {
            let r = self.laid_out;
            if r.is_multiple_of(CHECKPOINT_INTERVAL) {
                self.checkpoint(r);
            }
            if let Err(e) = self.layout_row(store, r) {
                self.restore(r);
                return Err(e);
            }
            self.laid_out = r + 1;
            self.open_frontier = r + 1 == store.len();
            if slicer.tick().await {
                cancel.check()?;
            }
        }
        Ok(self.rows())
    }

    /// Forgets rows `row ..` so the next `extend` recomputes them (after a store change).
    pub fn invalidate_from(&mut self, row: usize) {
        if row >= self.laid_out {
            return;
        }
        self.restore(row);
    }

    /// Restores the state of the nearest checkpoint at or before `target`.
    fn restore(&mut self, target: usize) {
        while self.checkpoints.last().is_some_and(|c| c.row > target) {
            self.checkpoints.pop();
        }
        let (restore_row, lines) = self
            .checkpoints
            .last()
            .map_or((0, Vec::new()), |c| (c.row, c.lines.clone()));
        self.lines = lines;
        self.by_key.clear();
        for line in &self.lines {
            self.by_key
                .entry(line.key.clone())
                .or_default()
                .push(line.id);
        }
        self.laid_out = restore_row;
        self.lane.truncate(restore_row);
        self.color.truncate(restore_row);
        self.edge_offsets.truncate(restore_row + 1);
        let cut = self.edge_offsets.get(restore_row).copied().map_or(0, idx) * EDGE_WORDS;
        self.edges.truncate(cut);
        self.pending_edges.retain(|_, words| {
            while words.last().is_some_and(|&w| w >= cut) {
                words.pop();
            }
            !words.is_empty()
        });
        self.open_frontier = false;
        if restore_row == 0 {
            self.first_oid = None;
        }
    }

    /// Reconciles the layout with store changes made since the last `extend`.
    fn sync<S: GraphStoreView + ?Sized>(&mut self, store: &S) -> Result<()> {
        if self.laid_out > 0 {
            let first_changed =
                store.is_empty() || self.first_oid.as_ref() != Some(&store.oid_at(0)?);
            if first_changed || store.len() < self.laid_out {
                self.invalidate_from(0);
            }
        }
        let pinned_row = self.pinned_tip.as_ref().and_then(|t| store.index_of(t));
        if pinned_row != self.pinned_row {
            let affected = match (pinned_row, self.pinned_row) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            self.pinned_row = pinned_row;
            if let Some(a) = affected
                && a < self.laid_out
            {
                self.invalidate_from(a);
            }
        }
        if self.open_frontier && store.len() > self.laid_out {
            self.invalidate_from(self.laid_out - 1);
        }
        self.retarget_pending(store);
        Ok(())
    }

    /// Lines waiting for a parent OID that has loaded since now wait for its row.
    fn retarget_pending<S: GraphStoreView + ?Sized>(&mut self, store: &S) {
        'restart: loop {
            for i in 0..self.lines.len() {
                let (id, oid, row) = match self.lines.get(i) {
                    Some(Line {
                        id,
                        key: LineKey::Pending(oid),
                        ..
                    }) => match store.index_of(oid) {
                        Some(row) => (*id, oid.clone(), row),
                        None => continue,
                    },
                    _ => continue,
                };
                if row < self.laid_out {
                    // Only a non-append change can load a parent above laid-out rows: start over.
                    self.invalidate_from(0);
                    continue 'restart;
                }
                let old = LineKey::Pending(oid);
                self.unregister(id, &old);
                let new = LineKey::Row(row);
                if let Some(line) = self.lines.get_mut(i) {
                    line.key = new.clone();
                }
                self.register(id, new);
                let LineKey::Pending(oid) = old else { continue };
                if let Some(words) = self.pending_edges.remove(&oid) {
                    let to_row = row32(row) & ROW_MASK;
                    for w in words {
                        if let Some(word) = self.edges.get_mut(w) {
                            *word = (*word & KIND_BIT) | to_row;
                        }
                    }
                }
            }
            break;
        }
    }

    fn checkpoint(&mut self, row: usize) {
        if self.checkpoints.last().is_some_and(|c| c.row >= row) {
            return;
        }
        self.checkpoints.push(Checkpoint {
            row,
            lines: self.lines.clone(),
        });
    }

    fn register(&mut self, id: u32, key: LineKey) {
        self.by_key.entry(key).or_default().push(id);
    }

    fn unregister(&mut self, id: u32, key: &LineKey) {
        if let Some(list) = self.by_key.get_mut(key) {
            list.retain(|&l| l != id);
            if list.is_empty() {
                self.by_key.remove(key);
            }
        }
    }

    fn position(&self, id: u32) -> Option<usize> {
        self.lines.iter().position(|l| l.id == id)
    }

    fn line(&self, id: u32) -> Option<&Line> {
        self.lines.iter().find(|l| l.id == id)
    }

    fn line_mut(&mut self, id: u32) -> Option<&mut Line> {
        self.lines.iter_mut().find(|l| l.id == id)
    }

    fn remove_line(&mut self, id: u32) {
        if let Some(i) = self.position(id) {
            self.lines.remove(i);
        }
    }

    fn push_line(
        &mut self,
        col: usize,
        from_col: usize,
        key: LineKey,
        merge: bool,
        pinned: bool,
    ) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let color = self.free_color();
        self.lines.push(Line {
            id,
            col,
            from_col,
            color,
            key,
            merge,
            pinned,
        });
        id
    }

    /// Leftmost column at or after the base that no live line uses.
    fn free_column(&self) -> usize {
        lowest_free(
            self.base,
            self.lines.iter().map(|l| l.col),
            self.lines.len(),
        )
    }

    /// Lowest colour id no live line uses.
    fn free_color(&self) -> usize {
        lowest_free(0, self.lines.iter().map(|l| l.color), self.lines.len())
    }

    /// Column the commit at `row` takes, given the lines waiting for it (`None`: no line waits).
    fn placement(&self, row: usize, waiting: &[u32]) -> Option<usize> {
        if Some(row) == self.pinned_row {
            return Some(0);
        }
        waiting
            .iter()
            .filter_map(|&id| self.line(id).map(|l| l.col))
            .min()
    }

    /// The key of parent `slot` of `row`, or `None` when it gets no line.
    fn parent_key<S: GraphStoreView + ?Sized>(
        store: &S,
        row: usize,
        parents: &[u32],
        slot: usize,
    ) -> Result<Option<LineKey>> {
        let p = parents.get(slot).copied().unwrap_or(NO_ROW);
        if p == NO_ROW {
            return Ok(Some(LineKey::Pending(store.parent_oid_at(row, slot)?)));
        }
        // A parent at or above its child violates the walk order (never with topo/date order).
        let p = idx(p);
        Ok((p > row).then_some(LineKey::Row(p)))
    }

    fn layout_row<S: GraphStoreView + ?Sized>(&mut self, store: &S, r: usize) -> Result<()> {
        if r == 0 {
            self.first_oid = Some(store.oid_at(0)?);
        }
        let waiting = self.by_key.remove(&LineKey::Row(r)).unwrap_or_default();
        let placed = self.placement(r, &waiting);
        let mut own = None;
        for &id in &waiting {
            let col = self.line(id).map(|l| l.col);
            if own.is_none() && col.is_some() && col == placed {
                own = Some(id);
            } else {
                self.remove_line(id);
            }
        }
        let (own, col) = if let (Some(id), Some(col)) = (own, placed) {
            (id, col)
        } else {
            let col = placed.unwrap_or_else(|| self.free_column());
            let pinned = Some(r) == self.pinned_row;
            (
                self.push_line(col, col, LineKey::Row(r), false, pinned),
                col,
            )
        };
        let own_color = self.line(own).map_or(0, |l| l.color);
        self.lane
            .push(u16::try_from(col.min(self.max_column)).unwrap_or(u16::MAX));
        self.color
            .push(u16::try_from(own_color).unwrap_or(u16::MAX));

        let parents = store.parents_of(r)?;
        let mut joins: Vec<(usize, u32)> = Vec::new();
        let first_key = if parents.is_empty() {
            None
        } else {
            Self::parent_key(store, r, parents, 0)?
        };
        match first_key {
            None => self.remove_line(own),
            Some(key) => {
                if let Some(line) = self.line_mut(own) {
                    line.key = key.clone();
                    line.merge = false;
                    line.from_col = col;
                }
                self.register(own, key);
            }
        }
        for slot in 1..parents.len() {
            let Some(key) = Self::parent_key(store, r, parents, slot)? else {
                continue;
            };
            let target = self.by_key.get(&key).and_then(|ids| {
                let mut best: Option<(u32, usize)> = None;
                for &id in ids {
                    if let Some(l) = self.line(id)
                        && best.is_none_or(|(_, c)| l.col < c)
                    {
                        best = Some((id, l.col));
                    }
                }
                best.map(|(id, _)| id)
            });
            if let Some(target) = target {
                joins.push((col, target));
                continue;
            }
            let free = self.free_column();
            let id = self.push_line(free, col, key.clone(), true, false);
            self.register(id, key);
        }
        if self.compact {
            self.compact_columns();
        }
        self.emit_edges(r, &joins);
        Ok(())
    }

    /// Closes gaps: live lines take consecutive columns in their current order.
    fn compact_columns(&mut self) {
        let mut order: Vec<usize> = (0..self.lines.len())
            .filter(|&i| self.lines.get(i).is_some_and(|l| !l.pinned))
            .collect();
        order.sort_by_key(|&i| self.lines.get(i).map_or(0, |l| l.col));
        for (c, i) in (self.base..).zip(order) {
            if let Some(line) = self.lines.get_mut(i) {
                line.col = c;
            }
        }
    }

    fn emit_edges(&mut self, r: usize, joins: &[(usize, u32)]) {
        let next_col = self
            .by_key
            .get(&LineKey::Row(r + 1))
            .and_then(|next| self.placement(r + 1, next))
            .unwrap_or(0);
        // (w0, w1, index of the target line in `lines`)
        let mut items: Vec<(u32, u32, usize)> = Vec::with_capacity(self.lines.len() + joins.len());
        let max_column = self.max_column;
        let pack = |from_col: usize, target: &Line, merge: bool| -> (u32, u32) {
            let to_col = if target.key == LineKey::Row(r + 1) {
                next_col
            } else {
                target.col
            };
            let to_row = match target.key {
                LineKey::Row(k) => row32(k) & ROW_MASK,
                LineKey::Pending(_) => ROW_MASK,
            };
            let from = row32(from_col.min(max_column));
            let to = row32(to_col.min(max_column));
            (
                from | (to << 16),
                (if merge { KIND_BIT } else { 0 }) | to_row,
            )
        };
        for (i, l) in self.lines.iter().enumerate() {
            let (w0, w1) = pack(l.from_col, l, l.merge);
            items.push((w0, w1, i));
        }
        for &(from_col, target) in joins {
            if let Some(i) = self.position(target)
                && let Some(l) = self.lines.get(i)
            {
                let (w0, w1) = pack(from_col, l, true);
                items.push((w0, w1, i));
            }
        }
        // Canonical order: by fromLane, toLane, then kind and target.
        items.sort_by_key(|&(w0, w1, _)| (w0 & 0xffff, w0 >> 16, w1));
        let start = self.edge_offsets.get(r).copied().unwrap_or(0);
        for &(w0, w1, i) in &items {
            self.edges.push(w0);
            self.edges.push(w1);
            if let Some(Line {
                key: LineKey::Pending(oid),
                ..
            }) = self.lines.get(i)
            {
                let word = self.edges.len() - 1;
                match self.pending_edges.get_mut(oid) {
                    Some(list) => list.push(word),
                    None => {
                        self.pending_edges.insert(oid.clone(), vec![word]);
                    }
                }
            }
        }
        self.edge_offsets.push(start + row32(items.len()));
        for l in &mut self.lines {
            l.from_col = l.col;
        }
    }
}

#[cfg(test)]
#[path = "lane_layout_tests.rs"]
mod tests;
