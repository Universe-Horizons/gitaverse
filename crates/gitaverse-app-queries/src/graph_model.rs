//! The walk state behind graph handles: a commit store, its lane layout and how to load more
//! (port of `queries/graph-model.ts`). Handles that show the same walk share one model (a handle
//! replaced only because labels or synthetic rows changed); `load` on any of them grows the
//! shared model (rows are only appended, so rows already read stay valid).

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::StreamExt;
use futures_lite::future::or;
use gitaverse_domain::{ObjectFormat, RepositoryInfo};
use gitaverse_graph::{CommitGraphStore, CommitGraphStoreOptions, UNLOADED_ROW};
use gitaverse_kernel::{AppError, CallOptions, CancellationToken, Result, TimerSource, YieldEvery};
use gitaverse_ports::{
    ColumnarBatch, GraphLayoutPort, GraphOrder, GraphQuery, GraphSourcePort, GraphStoreView,
    LaneLayoutOptions, OwnedLaneRows,
};

use crate::commit_graph_service::CommitGraphPresence;
use crate::domain_graph_layout::GraphLayoutFactory;
use crate::internal::call::lock;

/// How the next page is loaded: the walk's query and how many of its commits were streamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Paging {
    /// The query without `limit`/`skip` (tips pinned as object ids).
    pub(crate) query: GraphQuery,
    /// Commits of `query` streamed so far (the `skip` of the next page).
    pub(crate) streamed: u32,
}

/// Construction parameters of [`GraphModel`].
pub(crate) struct GraphModelInit {
    pub(crate) object_format: ObjectFormat,
    pub(crate) layout: GraphLayoutFactory,
    pub(crate) layout_options: LaneLayoutOptions,
    pub(crate) paging: Paging,
    pub(crate) order: GraphOrder,
    pub(crate) commit_graph: CommitGraphPresence,
    pub(crate) exhausted: bool,
    pub(crate) initial_capacity: Option<usize>,
}

/// The mutable part of a model, read by `rows()` while a load runs.
pub(crate) struct ModelState {
    /// The store; the `Arc` is unique except while a layout runs over it (appends need it
    /// unique, see [`GraphModel::append`]).
    pub(crate) store: Arc<CommitGraphStore>,
    pub(crate) lanes: Option<Arc<OwnedLaneRows>>,
    pub(crate) laid_out: usize,
    /// The walk is exhausted (every commit of `paging.query` is in the store).
    pub(crate) exhausted: bool,
    pub(crate) paging: Paging,
}

impl ModelState {
    /// Every loaded commit is laid out and the walk is exhausted.
    pub(crate) fn complete(&self) -> bool {
        self.exhausted && self.laid_out == self.store.len()
    }
}

/// Store, layout and paging of one walk.
pub(crate) struct GraphModel {
    pub(crate) layout: Arc<dyn GraphLayoutPort>,
    pub(crate) layout_options: LaneLayoutOptions,
    pub(crate) order: GraphOrder,
    pub(crate) commit_graph: CommitGraphPresence,
    state: Mutex<ModelState>,
    /// Serialises `run` tasks (the store must not change during a layout).
    queue: async_lock::Mutex<()>,
}

impl GraphModel {
    pub(crate) fn new(init: GraphModelInit) -> Self {
        let store = Arc::new(CommitGraphStore::new(CommitGraphStoreOptions {
            object_format: init.object_format,
            initial_capacity: init.initial_capacity,
        }));
        let layout = (init.layout)(&*store, &init.layout_options);
        Self {
            layout,
            layout_options: init.layout_options,
            order: init.order,
            commit_graph: init.commit_graph,
            state: Mutex::new(ModelState {
                store,
                lanes: None,
                laid_out: 0,
                exhausted: init.exhausted,
                paging: init.paging,
            }),
            queue: async_lock::Mutex::new(()),
        }
    }

    /// Runs `f` on the current state (synchronously; no lock is held afterwards).
    pub(crate) fn read<R>(&self, f: impl FnOnce(&ModelState) -> R) -> R {
        f(&lock(&self.state))
    }

    /// Every loaded commit is laid out and the walk is exhausted.
    pub(crate) fn complete(&self) -> bool {
        self.read(ModelState::complete)
    }

    /// Rows laid out so far.
    pub(crate) fn laid_out(&self) -> usize {
        self.read(|s| s.laid_out)
    }

    /// Runs `f` after every earlier `run` finished (the store must not change during a
    /// layout). A caller cancelled while queued gets its reason without running.
    pub(crate) async fn run<T, Fut>(
        &self,
        f: impl FnOnce() -> Fut,
        cancel: &CancellationToken,
    ) -> Result<T>
    where
        Fut: Future<Output = Result<T>>,
    {
        cancel.check()?;
        // The cancellation is polled first: a caller cancelled while queued never runs, even
        // when the queue frees up at the same time.
        let guard = or(async { Err(cancel.cancelled().await) }, async {
            Ok(self.queue.lock().await)
        })
        .await?;
        let out = f().await;
        drop(guard);
        out
    }

    /// Appends `batch` to the store.
    ///
    /// # Errors
    ///
    /// `Internal` when the batch is malformed or the store is shared (a defect).
    pub(crate) fn append(&self, batch: &ColumnarBatch) -> Result<()> {
        let mut state = lock(&self.state);
        let store = Arc::get_mut(&mut state.store)
            .ok_or_else(|| AppError::internal("graph store is shared during an append"))?;
        store.append(batch)?;
        Ok(())
    }

    /// Lays out every loaded row not laid out yet.
    ///
    /// # Errors
    ///
    /// `Cancelled`/`Timeout` (rows finished before stay laid out); the layout's errors.
    pub(crate) async fn lay_out(&self, o: &CallOptions) -> Result<()> {
        let (store, from) = self.read(|s| (Arc::clone(&s.store), s.laid_out));
        let n = store.len();
        if from >= n {
            return Ok(());
        }
        let r = self
            .layout
            .extend(&*store, from, n, &self.layout_options, o)
            .await;
        drop(store);
        // On failure the layout keeps the rows it finished; the next extend continues there.
        let rows = r?;
        let mut state = lock(&self.state);
        state.laid_out = rows.lane.len().min(state.store.len());
        state.lanes = Some(Arc::new(rows));
        Ok(())
    }

    /// Streams up to `limit` more commits of the walk (all remaining when `None`), appending
    /// and laying out every batch, and calls `progress` after each.
    ///
    /// Returns the number of commits streamed.
    ///
    /// # Errors
    ///
    /// The source's or the layout's errors. Batches that arrived before a failure stay in the
    /// store (`paging.streamed` counts them).
    pub(crate) async fn load(
        &self,
        source: &dyn GraphSourcePort,
        repo: &RepositoryInfo,
        limit: Option<u32>,
        o: &CallOptions,
        progress: &(dyn Fn() + Send + Sync),
    ) -> Result<u32> {
        self.lay_out(o).await?;
        let query = {
            let mut state = lock(&self.state);
            if state.exhausted || state.paging.query.include.is_empty() {
                state.exhausted = true;
                return Ok(0);
            }
            let streamed = state.paging.streamed;
            GraphQuery {
                skip: (streamed > 0).then_some(streamed),
                limit,
                ..state.paging.query.clone()
            }
        };
        let mut stream = source.stream(repo, &query, o);
        let mut count: u32 = 0;
        while let Some(batch) = stream.next().await {
            let n = u32::try_from(batch.count).unwrap_or(u32::MAX);
            if let Err(e) = self.append(&batch) {
                stream.cancel();
                return Err(e);
            }
            count = count.saturating_add(n);
            {
                let mut state = lock(&self.state);
                state.paging.streamed = state.paging.streamed.saturating_add(n);
            }
            if let Err(e) = self.lay_out(o).await {
                stream.cancel();
                return Err(e);
            }
            progress();
        }
        stream.completion().await?;
        if limit.is_none_or(|l| count < l) {
            lock(&self.state).exhausted = true;
        }
        Ok(count)
    }
}

/// Rows per batch when copying a store into another one.
const COPY_BATCH_ROWS: usize = 4096;
/// Time slice of a copy between yields.
const COPY_SLICE: Duration = Duration::from_millis(8);

/// Columnar batches holding rows `[0, store.len())` of `store`, handed to `sink` one by one (for
/// the replacement fast path: new commits first, then the old rows, without walking the history
/// again). Yields between batches when the time slice is used up.
///
/// # Errors
///
/// `Cancelled`/`Timeout` from `cancel` (checked before each batch); the sink's errors;
/// `Internal` for an inconsistent store.
pub(crate) async fn store_batches(
    store: &CommitGraphStore,
    clock: &dyn TimerSource,
    cancel: &CancellationToken,
    mut sink: impl FnMut(ColumnarBatch) -> Result<()>,
) -> Result<()> {
    let mut slicer = YieldEvery::new(COPY_SLICE, clock);
    let format = store.object_format();
    let len = store.len();
    let mut from = 0;
    while from < len {
        cancel.check()?;
        let to = len.min(from + COPY_BATCH_ROWS);
        let count = to - from;
        let mut batch = ColumnarBatch::empty(format);
        batch.count = count;
        batch.parent_offsets = Vec::with_capacity(count + 1);
        batch.parent_offsets.push(0);
        let mut parents: u32 = 0;
        for row in from..to {
            batch.oids.extend_from_slice(store.oid_bytes_at(row)?);
            for (slot, p) in store.parents_of(row)?.iter().enumerate() {
                if *p == UNLOADED_ROW {
                    batch
                        .parent_oids
                        .extend_from_slice(&store.parent_oid_at(row, slot)?.to_bytes());
                } else {
                    let p = usize::try_from(*p).unwrap_or(usize::MAX);
                    batch.parent_oids.extend_from_slice(store.oid_bytes_at(p)?);
                }
                parents += 1;
            }
            batch.parent_offsets.push(parents);
            batch.author_times.push(i64::from(store.time_at(row)?));
            let who = store.authors().get(store.author_at(row)?)?;
            batch.author_names.push(who.name.clone());
            batch.author_emails.push(who.email.clone());
            batch.subjects.push(store.subject_at(row)?.to_owned());
            batch.is_merge.push(store.is_merge_at(row)?);
        }
        sink(batch)?;
        from = to;
        slicer.tick().await;
    }
    Ok(())
}

#[cfg(test)]
#[path = "graph_model_tests.rs"]
mod tests;
