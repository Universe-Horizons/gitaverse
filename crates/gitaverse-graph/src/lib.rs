//! Gitaverse commit graph (layer L1): the columnar commit store and lane layout.
//!
//! Port of `packages/domain/src/graph` (`@gitaverse/domain`, module M-06), see
//! `docs/management/rust-port-plan.md`. Features F-001, F-002, F-004, F-005, F-006, F-007,
//! F-011, F-012, F-014, F-015, F-016, F-018. Deviations from TypeScript are listed in this
//! crate's `PARITY.md`.
//!
//! - [`ColumnarBatch`] (what graph sources produce) and [`GraphQuery`] (what they walk).
//! - [`CommitGraphStore`] behind the read-only [`GraphStoreView`] trait: packed OIDs, CSR parent
//!   rows, interned authors ([`AuthorTable`]), the open-addressing [`OidIndex`] /
//!   [`BorrowedOidIndex`], pending parents patched when they load.
//! - [`LaneLayout`] with [`LaneLayoutOptions`] `{ compact, pinned_branch_tip, max_lanes }`:
//!   incremental, time-sliced (`YieldEvery`) and cancellable; rows are [`LaneRows`] views whose
//!   edges are packed in [`EDGE_WORDS`] words ([`read_edge`], [`row_edges`]).
//! - [`RefDecorator`] (row labels with [`DecorationProvider`] badges), [`RefVisibility`],
//!   [`GraphFilters`] and [`resolve_graph_query`], [`SyntheticRows`] (WIP and stash rows),
//!   [`NearestBranchResolver`] and [`render_ascii`] (used by the golden tests).
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `store.indexOf(oid)` (-1 when absent) | [`GraphStoreView::index_of`] / [`GraphStoreView::index_of_bytes`] (`Option<usize>`) |
//! | row accessors that throw on a bad row | `Result<T>` with `ErrorCode::Internal` |
//! | `new LaneLayout(store, opts, clock)`, `extend(from, to, o)` | [`LaneLayout::new`]`(opts, clock)`, [`LaneLayout::extend`]`(&store, from, to, &opts)` |
//! | `noGraphFilters` | `GraphFilters::default()` |
//! | `targetBranchCandidates` | [`TARGET_BRANCH_CANDIDATES`] |
//! | `edgeKinds` | [`EDGE_KINDS`] |
//!
//! Rules: `docs/documentation/rust-coding-standards.md`.

mod author_table;
mod commit_graph_store;
mod filters;
mod lane_layout;
mod nearest_branch;
mod oid_index;
mod ref_decorator;
mod render_ascii;
mod synthetic_rows;
mod typed;
mod types;

#[cfg(test)]
mod golden_tests;
#[cfg(test)]
mod perf_tests;
#[cfg(test)]
mod test_fixtures;
#[cfg(test)]
mod test_invariants;

pub use author_table::AuthorTable;
pub use commit_graph_store::{CommitGraphStore, CommitGraphStoreOptions, GraphStoreView, RowRange};
pub use filters::{
    GraphFilters, RefVisibility, TARGET_BRANCH_CANDIDATES, ref_target, resolve_graph_query,
};
pub use lane_layout::{
    EDGE_KINDS, EDGE_WORDS, Edge, EdgeKind, LaneLayout, LaneLayoutOptions, LaneRows, OwnedLaneRows,
    UNLOADED_ROW, read_edge, row_edges,
};
pub use nearest_branch::NearestBranchResolver;
pub use oid_index::{BorrowedOidIndex, OidIndex, OidKeySource};
pub use ref_decorator::{
    Decoration, DecorationProvider, DecorationValue, RefDecorator, RowLabel, RowLabelKind,
    RowLabels,
};
pub use render_ascii::render_ascii;
pub use synthetic_rows::{
    OperationKind, StashRow, SyntheticRow, SyntheticRows, WipCounts, WipRow, WorktreeStatus,
};
pub use types::{ColumnarBatch, GraphOrder, GraphQuery, oid_len};
