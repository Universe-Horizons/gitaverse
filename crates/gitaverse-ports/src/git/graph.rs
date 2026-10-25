//! Graph ports: the columnar commit stream ([`GraphSourcePort`]) and the replaceable lane layout
//! ([`GraphLayoutPort`]), ADR-0002 decision 5. Port of `packages/ports/src/git/graph.ts`.
//!
//! TypeScript declares `ColumnarBatch`, `GraphStoreView`, `AuthorLookup`, `LaneLayoutOptions`
//! and `LaneRows` structurally here, because `domain/graph` cannot import ports. In Rust the
//! ports crate depends on `gitaverse-graph`, so these are the graph crate's own types,
//! re-exported: there is exactly one definition, and the structural-match checks of
//! `ports.type.test.ts` hold by construction.

use gitaverse_domain::RepositoryInfo;
use gitaverse_kernel::{BoxFuture, CallOptions, Result, ResultStream};

pub use gitaverse_graph::{
    AuthorTable, ColumnarBatch, GraphOrder, GraphStoreView, LaneLayoutOptions, LaneRows,
    OwnedLaneRows,
};

use super::queries::GraphQuery;

/// Interned author lookup of a graph store: TypeScript's structural `AuthorLookup` is the
/// graph crate's [`AuthorTable`] (`get(id)` and `len()`).
pub type AuthorLookup = AuthorTable;

/// Streams the commits of a revision walk.
pub trait GraphSourcePort: Send + Sync {
    /// Streams `query` in batches. The stream is back-pressured and cancellable
    /// ([`ResultStream::cancel`], `opts.cancel`); the completion is `Err` with
    /// `UnknownRevision` for a bad tip, `Cancelled`, `Timeout` or `ParseError` (with `partial`
    /// when batches were already yielded).
    fn stream(
        &self,
        repo: &RepositoryInfo,
        query: &GraphQuery,
        opts: &CallOptions,
    ) -> ResultStream<ColumnarBatch>;
}

/// Computes lanes incrementally (the default implementation is the graph crate's `LaneLayout`;
/// a native or background implementation may replace it).
pub trait GraphLayoutPort: Send + Sync {
    /// Lays out rows `from..to` of `store` and returns the rows laid out so far (at least
    /// `to`). Time-sliced (yields between slices).
    ///
    /// TypeScript returns views into the layout's arrays; a Rust future cannot hand out
    /// borrows of state the port mutates behind `&self`, so the rows come back as an owned
    /// copy ([`OwnedLaneRows`]). In-process callers that want views use the graph crate's
    /// `LaneLayout` directly ([`LaneRows`]).
    ///
    /// # Errors
    ///
    /// `Cancelled` on cancellation, `InvalidArgument` for an out-of-range window.
    fn extend<'a>(
        &'a self,
        store: &'a dyn GraphStoreView,
        from: usize,
        to: usize,
        layout: &'a LaneLayoutOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<OwnedLaneRows>>;
}
