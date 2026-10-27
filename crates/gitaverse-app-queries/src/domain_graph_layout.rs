//! `DomainGraphLayout`: the graph crate's lane layout behind `GraphLayoutPort` (port of
//! `queries/domain-graph-layout.ts`).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_graph::LaneLayout;
use gitaverse_kernel::{BoxFuture, CallOptions, Result, TimerSource};
use gitaverse_ports::{GraphLayoutPort, GraphStoreView, LaneLayoutOptions, OwnedLaneRows};

use crate::internal::call::invalid_argument;

/// Builds the layout of one store (the `layout` dependency of `CommitGraphService`). The store
/// is passed so the layout can recognise it later; it is not kept.
pub type GraphLayoutFactory =
    Arc<dyn Fn(&dyn GraphStoreView, &LaneLayoutOptions) -> Arc<dyn GraphLayoutPort> + Send + Sync>;

/// The address of a store, its identity for [`DomainGraphLayout`].
fn address_of(store: &dyn GraphStoreView) -> usize {
    std::ptr::from_ref(store).cast::<()>().addr()
}

/// Adapts the graph crate's incremental, time-sliced [`LaneLayout`] to [`GraphLayoutPort`]
/// (Adapter, Strategy: a background or native layout can replace it).
///
/// One instance lays out one store with fixed options, given at construction: `extend` refuses
/// another store with `InvalidArgument` and ignores its `layout` argument (a layout cannot
/// change strategy half-way; build a new one instead). Laying out `[0, n)` in any number of
/// `extend` calls equals one call, also when the store grew by `append` in between.
pub struct DomainGraphLayout {
    store: usize,
    layout: async_lock::Mutex<LaneLayout>,
    len: AtomicUsize,
}

impl std::fmt::Debug for DomainGraphLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DomainGraphLayout")
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

impl DomainGraphLayout {
    /// The layout of `store` with `opts`, time-sliced on `clock`.
    pub fn new(
        store: &dyn GraphStoreView,
        opts: &LaneLayoutOptions,
        clock: Arc<dyn TimerSource>,
    ) -> Self {
        Self {
            store: address_of(store),
            layout: async_lock::Mutex::new(LaneLayout::new(opts.clone(), clock)),
            len: AtomicUsize::new(0),
        }
    }

    /// A [`GraphLayoutFactory`] creating `DomainGraphLayout`s on `clock`.
    pub fn factory(clock: Arc<dyn TimerSource>) -> GraphLayoutFactory {
        Arc::new(move |store, opts| {
            Arc::new(Self::new(store, opts, Arc::clone(&clock))) as Arc<dyn GraphLayoutPort>
        })
    }

    /// Rows laid out so far.
    pub fn len(&self) -> usize {
        self.len.load(Ordering::SeqCst)
    }

    /// Whether no row is laid out yet.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    async fn run(
        &self,
        store: &dyn GraphStoreView,
        from: usize,
        to: usize,
        opts: &CallOptions,
    ) -> Result<OwnedLaneRows> {
        if address_of(store) != self.store {
            return Err(invalid_argument(
                "error.graph.layoutStore",
                "This layout belongs to another commit graph store.",
                &[],
            ));
        }
        let mut layout = self.layout.lock().await;
        let result = layout
            .extend(store, from, to, opts)
            .await
            .map(|rows| rows.to_owned_rows());
        self.len.store(layout.len(), Ordering::SeqCst);
        result
    }
}

impl GraphLayoutPort for DomainGraphLayout {
    fn extend<'a>(
        &'a self,
        store: &'a dyn GraphStoreView,
        from: usize,
        to: usize,
        _layout: &'a LaneLayoutOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<OwnedLaneRows>> {
        Box::pin(self.run(store, from, to, opts))
    }
}
