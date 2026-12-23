//! Recording of session events and engine calls, in the order they happened (port of
//! `recorder.ts`): [`RecordedEvents`], [`RecordedCall`], [`Recorder`], [`record_engine`],
//! [`subscribe_all`] and the shared [`Sequence`] (TS `makeSequence`).
//!
//! Differences from TypeScript:
//!
//! - TS wraps every port with a `Proxy`; Rust has no reflection, so each port trait has a
//!   recording implementation. Recorded arguments leave out the repository (TS `args[0]`) and
//!   the call options, which are kept apart ([`RecordedCall::priority`],
//!   [`RecordedCall::timeout`], [`RecordedCall::cancel`]): TS `args[1]` is Rust `args[0]`. Read
//!   port arguments are recorded as JSON; write port arguments, whose option types are not all
//!   serialisable, as their `Debug` text (a JSON string).
//! - A [`Hook`] may answer a read port call in place of the engine (TS tests monkeypatch the
//!   read model's methods instead).
//! - Events are typed: [`RecordedEvents<E>`] stores the event values, and a test session
//!   records [`SessionEvent`]s.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gitaverse_app_session::{RepoChanged, RepoEvent, RepoLockEvent};
use gitaverse_domain::{
    Blob, BlobInfo, ChangeArea, Commit, CommitSummary, ConfigEntry, Diff, DiffOptions, FileDiff,
    FileHistoryEntry, HeadState, Oid, Ref, RefName, RepoPath, RepoRelativePath, RepositoryInfo,
    RepositoryOperationState, Revspec, SignatureStatus, StashRef, Submodule, TreeEntry,
    WorkingTreeStatus, Worktree,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, EventBus, Priority, Release, Result,
    ResultStream,
};
use gitaverse_ports::{
    ApplyPatchOptions, BlobPort, BlobReadOptions, BranchCreateOptions, BranchDeleteOptions,
    BranchPort, BranchRenameOptions, CheckoutOptions, CleanOptions, ColumnarBatch, CommitGraphInfo,
    CommitGraphWriteOptions, CommitLogPort, CommitOptions, CommitPort, CommitQuery, ConfigPort,
    ConfigScope, ContainingRefKind, DiffPort, DiffSpec, ExpectedOld, FileHistoryOptions,
    FileHistoryPort, GcOptions, GitEngine, GraphQuery, GraphSourcePort, HookInfo, HooksPort,
    InitOptions, MaintenancePort, PathSelection, PathSides, Pathspec, ReadTreeOptions,
    RefEnrichField, RefListOptions, RefUpdatePort, RefsPort, RepositoryDiscoveryPort, ResetOptions,
    ResetPort, RevertOptions, RevertPort, StashApplyOptions, StashApplyPathsOptions, StashPort,
    StashPushOptions, StatusOptions, StatusPort, SubmoduleAddOptions, SubmoduleDeinitOptions,
    SubmodulePort, SubmoduleUpdateOptions, TagCreateOptions, TagPort, TreeListing, UpdatableRef,
    UpstreamOptions, WorkingTreePort, WorktreeAddOptions, WorktreePort, WorktreeRemoveOptions,
    WriteTreeOptions,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// --- sequence ----------------------------------------------------------------------------------

/// A counter shared by events and calls so their interleaving can be asserted (TS
/// `makeSequence`). Clones share the counter.
#[derive(Debug, Clone, Default)]
pub struct Sequence(Arc<AtomicUsize>);

impl Sequence {
    /// A sequence starting at 0.
    pub fn new() -> Self {
        Self::default()
    }

    /// The next number (0, 1, 2, ...).
    pub fn next(&self) -> usize {
        self.0.fetch_add(1, Ordering::SeqCst)
    }
}

/// A new [`Sequence`] (TS `makeSequence`).
pub fn make_sequence() -> Sequence {
    Sequence::new()
}

// --- events ------------------------------------------------------------------------------------

/// One recorded event (TS `RecordedEvent`): `event_type` names the source bus and event
/// (`repo.changed`, `lock.writeStart`).
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedEvent<E> {
    /// Position in the shared order of all recorded events and calls (0-based).
    pub seq: usize,
    /// The event type (TS `type`).
    pub event_type: String,
    /// The payload.
    pub event: E,
}

/// Ordered log of events (TS `RecordedEvents`). Clones share the log. `of_type` returns
/// payloads (not wrappers).
#[derive(Debug)]
pub struct RecordedEvents<E> {
    items: Arc<Mutex<Vec<RecordedEvent<E>>>>,
    next: Sequence,
}

impl<E> Clone for RecordedEvents<E> {
    fn clone(&self) -> Self {
        Self {
            items: Arc::clone(&self.items),
            next: self.next.clone(),
        }
    }
}

impl<E: Clone> RecordedEvents<E> {
    /// An empty log numbering its events from `next`.
    pub fn new(next: Sequence) -> Self {
        Self {
            items: Arc::default(),
            next,
        }
    }

    /// Every event in order (TS `all`).
    pub fn all(&self) -> Vec<RecordedEvent<E>> {
        lock(&self.items).clone()
    }

    /// The number of events recorded (TS `length`).
    pub fn len(&self) -> usize {
        lock(&self.items).len()
    }

    /// Whether nothing is recorded.
    pub fn is_empty(&self) -> bool {
        lock(&self.items).is_empty()
    }

    /// Event types in order (for ordering assertions).
    pub fn types(&self) -> Vec<String> {
        lock(&self.items)
            .iter()
            .map(|e| e.event_type.clone())
            .collect()
    }

    /// Payloads of events of `event_type`, in order.
    pub fn of_type(&self, event_type: &str) -> Vec<E> {
        lock(&self.items)
            .iter()
            .filter(|e| e.event_type == event_type)
            .map(|e| e.event.clone())
            .collect()
    }

    /// Forgets everything recorded so far (the shared sequence keeps counting).
    pub fn clear(&self) {
        lock(&self.items).clear();
    }

    /// Appends `event` as `event_type`, numbered from the shared sequence.
    pub fn record(&self, event_type: impl Into<String>, event: E) {
        let seq = self.next.next();
        lock(&self.items).push(RecordedEvent {
            seq,
            event_type: event_type.into(),
            event,
        });
    }
}

/// The events a test session records (TS `KnownEvents`): the session's `repo.*` and
/// `refresh.failed` events and its lock's `lock.writeStart`/`lock.writeEnd`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    /// An event of the session's bus.
    Repo(RepoEvent),
    /// An event of the session's lock.
    Lock(RepoLockEvent),
}

impl SessionEvent {
    /// The recorded type: the TS event name of a session event, `lock.writeStart` or
    /// `lock.writeEnd` for a lock event.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Repo(e) => e.name(),
            Self::Lock(RepoLockEvent::WriteStart { .. }) => "lock.writeStart",
            Self::Lock(RepoLockEvent::WriteEnd { .. }) => "lock.writeEnd",
        }
    }

    /// The payload of a `repo.changed` event.
    pub fn changed(&self) -> Option<&RepoChanged> {
        match self {
            Self::Repo(RepoEvent::Changed(c)) => Some(c),
            _ => None,
        }
    }

    /// The areas of a lock event (TS `touches`).
    pub fn touches(&self) -> Option<&[ChangeArea]> {
        match self {
            Self::Lock(
                RepoLockEvent::WriteStart { touches } | RepoLockEvent::WriteEnd { touches },
            ) => Some(touches),
            Self::Repo(_) => None,
        }
    }
}

impl RecordedEvents<SessionEvent> {
    /// The `repo.changed` payloads, in order (TS `ofType('repo.changed')`).
    pub fn changed(&self) -> Vec<RepoChanged> {
        lock(&self.items)
            .iter()
            .filter_map(|e| e.event.changed().cloned())
            .collect()
    }
}

/// Subscribes `f` to the events of `bus` whose `name` is one of `types`; returns one release
/// for all of them (TS `subscribeAll`; a Rust bus carries one event enum, so the subscription
/// filters by name).
pub fn subscribe_all<E, N, F>(bus: &EventBus<E>, types: &[&'static str], name: N, f: F) -> Release
where
    E: Send + Sync + 'static,
    N: Fn(&E) -> &'static str + Send + Sync + 'static,
    F: Fn(&'static str, &E) + Send + Sync + 'static,
{
    let types = types.to_vec();
    bus.on(move |event| {
        let n = name(event);
        if types.contains(&n) {
            f(n, event);
        }
    })
}

// --- calls -------------------------------------------------------------------------------------

/// One call to an engine port method (TS `RecordedCall`).
#[derive(Debug, Clone)]
pub struct RecordedCall {
    /// Position in the order of all recorded events and calls (0-based).
    pub seq: usize,
    /// The engine slot (`refs`, `status`, `refUpdate`, ...).
    pub port: &'static str,
    /// The method (TS name: `containingRefs`, `revParse`, ...).
    pub method: &'static str,
    /// The arguments without the repository and the call options: JSON for read ports, the
    /// `Debug` text for write ports.
    pub args: Vec<Value>,
    /// The call's priority.
    pub priority: Option<Priority>,
    /// The call's timeout.
    pub timeout: Option<Duration>,
    /// The call's cancellation token.
    pub cancel: CancellationToken,
}

impl RecordedCall {
    /// `port.method` (`refs.list`).
    pub fn name(&self) -> String {
        format!("{}.{}", self.port, self.method)
    }
}

/// Runs before a read port method (TS: a monkeypatched read-model method). `None` lets the
/// engine answer; `Some(result)` answers in its place (the value is the method's result as
/// JSON).
pub type Hook =
    Arc<dyn Fn(RecordedCall) -> BoxFuture<'static, Option<Result<Value>>> + Send + Sync>;

/// The recorded calls and the installed hooks of one engine (TS: the `calls` array
/// `recordEngine` appends to).
#[derive(Default)]
pub struct Recorder {
    calls: Mutex<Vec<RecordedCall>>,
    hooks: Mutex<HashMap<String, Hook>>,
    seq: Sequence,
}

impl fmt::Debug for Recorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Recorder")
            .field("calls", &lock(&self.calls).len())
            .finish_non_exhaustive()
    }
}

fn json(value: &impl Serialize) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn debug(value: &impl fmt::Debug) -> Value {
    Value::String(format!("{value:?}"))
}

impl Recorder {
    /// A recorder numbering its calls from `seq` (shared with a [`RecordedEvents`]).
    pub fn with_sequence(seq: Sequence) -> Self {
        Self {
            calls: Mutex::default(),
            hooks: Mutex::default(),
            seq,
        }
    }

    /// Every call so far, in order.
    pub fn calls(&self) -> Vec<RecordedCall> {
        lock(&self.calls).clone()
    }

    /// The number of calls so far.
    pub fn len(&self) -> usize {
        lock(&self.calls).len()
    }

    /// Whether no call was recorded.
    pub fn is_empty(&self) -> bool {
        lock(&self.calls).is_empty()
    }

    /// Forgets every call after the first `len`.
    pub fn truncate(&self, len: usize) {
        lock(&self.calls).truncate(len);
    }

    /// Calls of `name` (`refs.enrich`), in order.
    pub fn calls_of(&self, name: &str) -> Vec<RecordedCall> {
        lock(&self.calls)
            .iter()
            .filter(|c| c.name() == name)
            .cloned()
            .collect()
    }

    /// Installs (or replaces) the hook of `name` (`refs.list`).
    pub fn hook(&self, name: &str, hook: Hook) {
        lock(&self.hooks).insert(name.to_owned(), hook);
    }

    /// Removes the hook of `name`.
    pub fn unhook(&self, name: &str) {
        lock(&self.hooks).remove(name);
    }

    /// Runs `before` ahead of every call of `name`, then lets the engine answer.
    pub fn before<F, Fut>(&self, name: &str, before: F)
    where
        F: Fn(RecordedCall) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let before = Arc::new(before);
        self.hook(
            name,
            Arc::new(move |call| {
                let fut = before(call);
                Box::pin(async move {
                    fut.await;
                    None
                })
            }),
        );
    }

    /// Appends a call (numbered from the shared sequence) and returns it.
    pub fn record(
        &self,
        port: &'static str,
        method: &'static str,
        args: Vec<Value>,
        opts: &CallOptions,
    ) -> RecordedCall {
        let call = RecordedCall {
            seq: self.seq.next(),
            port,
            method,
            args,
            priority: opts.priority,
            timeout: opts.timeout,
            cancel: opts.cancel.clone(),
        };
        lock(&self.calls).push(call.clone());
        call
    }

    async fn intercept<T, F, Fut>(&self, call: RecordedCall, inner: F) -> Result<T>
    where
        T: DeserializeOwned,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let hook = lock(&self.hooks).get(&call.name()).cloned();
        if let Some(hook) = hook
            && let Some(answer) = hook(call).await
        {
            return answer.and_then(|v| {
                serde_json::from_value(v)
                    .map_err(|e| AppError::internal(format!("hook answer: {e}")))
            });
        }
        inner().await
    }
}

// --- read ports --------------------------------------------------------------------------------

struct Rec<P: ?Sized> {
    inner: Arc<P>,
    rec: Arc<Recorder>,
}

impl RepositoryDiscoveryPort for Rec<dyn RepositoryDiscoveryPort> {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        let call = self.rec.record(
            "discovery",
            "discover",
            vec![json(&path.to_string_lossy())],
            opts,
        );
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.discover(path, opts)),
        )
    }

    fn head<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        let call = self.rec.record("discovery", "head", Vec::new(), opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.head(repo, opts)),
        )
    }

    fn operation_state<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryOperationState>> {
        let call = self
            .rec
            .record("discovery", "operationState", Vec::new(), opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.operation_state(repo, opts)),
        )
    }

    fn init<'a>(
        &'a self,
        path: &'a Path,
        init: &'a InitOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        let call = self.rec.record(
            "discovery",
            "init",
            vec![json(&path.to_string_lossy()), json(init)],
            opts,
        );
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.init(path, init, opts)),
        )
    }
}

impl GraphSourcePort for Rec<dyn GraphSourcePort> {
    fn stream(
        &self,
        repo: &RepositoryInfo,
        query: &GraphQuery,
        opts: &CallOptions,
    ) -> ResultStream<ColumnarBatch> {
        self.rec.record("graph", "stream", vec![json(query)], opts);
        self.inner.stream(repo, query, opts)
    }
}

impl CommitLogPort for Rec<dyn CommitLogPort> {
    fn commit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Commit>> {
        let call = self.rec.record("log", "commit", vec![json(oid)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.commit(repo, oid, opts)),
        )
    }

    fn commits<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Commit>>> {
        let call = self.rec.record("log", "commits", vec![json(&oids)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.commits(repo, oids, opts)),
        )
    }

    fn search(
        &self,
        repo: &RepositoryInfo,
        query: &CommitQuery,
        opts: &CallOptions,
    ) -> ResultStream<CommitSummary> {
        self.rec.record("log", "search", vec![json(query)], opts);
        self.inner.search(repo, query, opts)
    }

    fn rev_parse<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        let call = self.rec.record("log", "revParse", vec![json(rev)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.rev_parse(repo, rev, opts)),
        )
    }

    fn merge_base<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        let call = self
            .rec
            .record("log", "mergeBase", vec![json(a), json(b)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.merge_base(repo, a, b, opts)),
        )
    }

    fn is_ancestor<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<bool>> {
        let call = self
            .rec
            .record("log", "isAncestor", vec![json(a), json(b)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.is_ancestor(repo, a, b, opts)),
        )
    }

    fn containing_refs<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        kind: ContainingRefKind,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RefName>>> {
        let call = self
            .rec
            .record("log", "containingRefs", vec![json(oid), json(&kind)], opts);
        Box::pin(self.rec.intercept(call, move || {
            self.inner.containing_refs(repo, oid, kind, opts)
        }))
    }

    fn count_unreferenced<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        without: Option<&'a RefName>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u32>> {
        let call = self.rec.record(
            "log",
            "countUnreferenced",
            vec![json(oid), json(&without)],
            opts,
        );
        Box::pin(self.rec.intercept(call, move || {
            self.inner.count_unreferenced(repo, oid, without, opts)
        }))
    }
}

impl RefsPort for Rec<dyn RefsPort> {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        list: &'a RefListOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        let call = self.rec.record("refs", "list", vec![json(list)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.list(repo, list, opts)),
        )
    }

    fn enrich<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        refs: &'a [RefName],
        fields: &'a [RefEnrichField],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        let call = self
            .rec
            .record("refs", "enrich", vec![json(&refs), json(&fields)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.enrich(repo, refs, fields, opts)),
        )
    }

    fn stashes<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<StashRef>>> {
        let call = self.rec.record("refs", "stashes", Vec::new(), opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.stashes(repo, opts)),
        )
    }
}

impl StatusPort for Rec<dyn StatusPort> {
    fn status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        let call = self
            .rec
            .record("status", "status", vec![json(status)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.status(repo, status, opts)),
        )
    }

    fn ignored_entries<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let call = self
            .rec
            .record("status", "ignoredEntries", Vec::new(), opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.ignored_entries(repo, opts)),
        )
    }

    fn ignored_directories<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let call = self
            .rec
            .record("status", "ignoredDirectories", Vec::new(), opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.ignored_directories(repo, opts)),
        )
    }

    fn ignored_paths<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [String],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let call = self
            .rec
            .record("status", "ignoredPaths", vec![json(&paths)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.ignored_paths(repo, paths, opts)),
        )
    }

    fn unwatched_changes<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let call = self
            .rec
            .record("status", "unwatchedChanges", Vec::new(), opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.unwatched_changes(repo, opts)),
        )
    }

    fn submodule_paths<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let call = self
            .rec
            .record("status", "submodulePaths", Vec::new(), opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.submodule_paths(repo, opts)),
        )
    }
}

impl DiffPort for Rec<dyn DiffPort> {
    fn summary<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        spec: &'a DiffSpec,
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Diff>> {
        let call = self
            .rec
            .record("diff", "summary", vec![json(spec), json(diff)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.summary(repo, spec, diff, opts)),
        )
    }

    fn file<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        spec: &'a DiffSpec,
        path: &'a RepoRelativePath,
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<FileDiff>> {
        let call = self.rec.record(
            "diff",
            "file",
            vec![json(spec), json(path), json(diff)],
            opts,
        );
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.file(repo, spec, path, diff, opts)),
        )
    }

    fn patch(
        &self,
        repo: &RepositoryInfo,
        spec: &DiffSpec,
        paths: &[RepoRelativePath],
        diff: &DiffOptions,
        opts: &CallOptions,
    ) -> ResultStream<FileDiff> {
        self.rec.record(
            "diff",
            "patch",
            vec![json(spec), json(&paths), json(diff)],
            opts,
        );
        self.inner.patch(repo, spec, paths, diff, opts)
    }

    fn combined_summary<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Diff>> {
        let call = self.rec.record(
            "diff",
            "combinedSummary",
            vec![json(&oids), json(diff)],
            opts,
        );
        Box::pin(self.rec.intercept(call, move || {
            self.inner.combined_summary(repo, oids, diff, opts)
        }))
    }
}

impl BlobPort for Rec<dyn BlobPort> {
    fn read<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        read: &'a BlobReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Blob>> {
        let call = self.rec.record(
            "blob",
            "read",
            vec![json(rev), json(path), json(read)],
            opts,
        );
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.read(repo, rev, path, read, opts)),
        )
    }

    fn info<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BlobInfo>> {
        let call = self
            .rec
            .record("blob", "info", vec![json(rev), json(path)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.info(repo, rev, path, opts)),
        )
    }

    fn ls_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: Option<&'a RepoRelativePath>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        let call = self
            .rec
            .record("blob", "lsTree", vec![json(rev), json(&path)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.ls_tree(repo, rev, path, opts)),
        )
    }

    fn ls_tree_recursive<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        limit: Option<usize>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<TreeListing>> {
        let call = self.rec.record(
            "blob",
            "lsTreeRecursive",
            vec![json(rev), json(&limit)],
            opts,
        );
        Box::pin(self.rec.intercept(call, move || {
            self.inner.ls_tree_recursive(repo, rev, limit, opts)
        }))
    }
}

impl FileHistoryPort for Rec<dyn FileHistoryPort> {
    fn history(
        &self,
        repo: &RepositoryInfo,
        path: &RepoRelativePath,
        history: &FileHistoryOptions,
        opts: &CallOptions,
    ) -> ResultStream<FileHistoryEntry> {
        self.rec
            .record("history", "history", vec![json(path), json(history)], opts);
        self.inner.history(repo, path, history, opts)
    }
}

impl ConfigPort for Rec<dyn ConfigPort> {
    fn list<'a>(
        &'a self,
        repo: Option<&'a RepositoryInfo>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>> {
        let call = self.rec.record("config", "list", Vec::new(), opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.list(repo, opts)),
        )
    }

    fn get<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        let call = self.rec.record("config", "get", vec![json(&key)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.get(repo, key, opts)),
        )
    }

    fn set<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        value: &'a str,
        scope: ConfigScope,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let call = self.rec.record(
            "config",
            "set",
            vec![json(&key), json(&value), json(&scope)],
            opts,
        );
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.set(repo, key, value, scope, opts)),
        )
    }

    fn unset<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        scope: ConfigScope,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let call = self
            .rec
            .record("config", "unset", vec![json(&key), json(&scope)], opts);
        Box::pin(
            self.rec
                .intercept(call, move || self.inner.unset(repo, key, scope, opts)),
        )
    }
}

// --- write ports -------------------------------------------------------------------------------

/// Implements a write port for `Rec<dyn Port>`: every method records its arguments (as `Debug`
/// text) and forwards to the inner port. Each method takes the repository first and the call
/// options last.
macro_rules! record_write_port {
    ($port_trait:ident, $port:literal, {
        $( fn $name:ident = $ts:literal ( $( $arg:ident : $ty:ty ),* ) -> $ret:ty; )*
    }) => {
        impl $port_trait for Rec<dyn $port_trait> {
            $(
                fn $name<'a>(
                    &'a self,
                    repo: &'a RepositoryInfo,
                    $( $arg: $ty, )*
                    opts: &'a CallOptions,
                ) -> BoxFuture<'a, Result<$ret>> {
                    self.rec.record($port, $ts, vec![$( debug(&$arg) ),*], opts);
                    $port_trait::$name(&*self.inner, repo, $( $arg, )* opts)
                }
            )*
        }
    };
}

record_write_port!(WorkingTreePort, "workingTree", {
    fn stage = "stage"(paths: &'a PathSelection) -> ();
    fn unstage = "unstage"(paths: &'a PathSelection) -> ();
    fn apply_patch = "applyPatch"(patch: &'a str, apply: &'a ApplyPatchOptions) -> ();
    fn discard = "discard"(paths: &'a [Pathspec], sides: &'a PathSides) -> ();
    fn clean = "clean"(paths: Option<&'a [Pathspec]>, clean: &'a CleanOptions)
        -> Vec<RepoRelativePath>;
    fn restore = "restore"(rev: &'a Revspec, paths: &'a [Pathspec], sides: &'a PathSides) -> ();
    fn remove_from_index = "removeFromIndex"(paths: &'a [Pathspec]) -> ();
});

record_write_port!(CommitPort, "commit", {
    fn commit = "commit"(commit: &'a CommitOptions) -> Oid;
    fn verify = "verify"(oid: &'a Oid) -> SignatureStatus;
});

record_write_port!(BranchPort, "branch", {
    fn create = "create"(create: &'a BranchCreateOptions) -> Ref;
    fn delete = "delete"(delete: &'a BranchDeleteOptions) -> ();
    fn rename = "rename"(rename: &'a BranchRenameOptions) -> Ref;
    fn checkout = "checkout"(checkout: &'a CheckoutOptions) -> HeadState;
    fn set_upstream = "setUpstream"(upstream: &'a UpstreamOptions) -> ();
});

record_write_port!(TagPort, "tag", {
    fn create = "create"(create: &'a TagCreateOptions) -> Ref;
    fn delete = "delete"(name: &'a RefName) -> ();
});

record_write_port!(StashPort, "stash", {
    fn push = "push"(push: &'a StashPushOptions) -> Option<StashRef>;
    fn apply = "apply"(index: u32, apply: &'a StashApplyOptions) -> ();
    fn pop = "pop"(index: u32, apply: &'a StashApplyOptions) -> ();
    fn drop = "drop"(index: u32) -> ();
    fn apply_paths = "applyPaths"(
        index: u32,
        paths: &'a [Pathspec],
        apply: &'a StashApplyPathsOptions
    ) -> ();
    fn rename = "rename"(index: u32, message: &'a str) -> StashRef;
    fn create = "create"(paths: Option<&'a [Pathspec]>) -> Option<Oid>;
    fn store = "store"(oid: &'a Oid, message: &'a str) -> ();
});

record_write_port!(ResetPort, "reset", {
    fn reset = "reset"(reset: &'a ResetOptions) -> ();
});

record_write_port!(RevertPort, "revert", {
    fn revert = "revert"(revert: &'a RevertOptions) -> ();
});

record_write_port!(RefUpdatePort, "refUpdate", {
    fn update = "update"(
        name: &'a UpdatableRef,
        new_oid: &'a Oid,
        expected_old: &'a ExpectedOld,
        reason: &'a str
    ) -> ();
    fn delete = "delete"(name: &'a RefName, expected_old: Option<&'a Oid>) -> ();
    fn symbolic_update = "symbolicUpdate"(name: &'a UpdatableRef, target: &'a RefName) -> ();
    fn write_tree = "writeTree"(write: &'a WriteTreeOptions) -> Oid;
    fn read_tree = "readTree"(treeish: &'a Revspec, read: &'a ReadTreeOptions) -> ();
    fn commit_tree = "commitTree"(tree: &'a Oid, parents: &'a [Oid], message: &'a str) -> Oid;
    fn mktree = "mktree"(entries: &'a [TreeEntry]) -> Oid;
    fn hash_object = "hashObject"(data: &'a [u8]) -> Oid;
    fn update_index_refresh = "updateIndexRefresh"() -> ();
});

record_write_port!(WorktreePort, "worktree", {
    fn list = "list"() -> Vec<Worktree>;
    fn add = "add"(add: &'a WorktreeAddOptions) -> Worktree;
    fn remove = "remove"(path: &'a RepoPath, remove: &'a WorktreeRemoveOptions) -> ();
    fn lock = "lock"(path: &'a RepoPath, reason: Option<&'a str>) -> ();
    fn unlock = "unlock"(path: &'a RepoPath) -> ();
    fn forget = "forget"(path: &'a RepoPath) -> ();
    fn prune = "prune"() -> ();
});

record_write_port!(SubmodulePort, "submodule", {
    fn list = "list"() -> Vec<Submodule>;
    fn add = "add"(add: &'a SubmoduleAddOptions) -> Submodule;
    fn init = "init"(paths: Option<&'a [RepoRelativePath]>) -> ();
    fn update = "update"(update: &'a SubmoduleUpdateOptions) -> ();
    fn deinit = "deinit"(path: &'a RepoRelativePath, deinit: &'a SubmoduleDeinitOptions) -> ();
    fn remove = "remove"(path: &'a RepoRelativePath) -> ();
});

record_write_port!(HooksPort, "hooks", {
    fn list = "list"() -> Vec<HookInfo>;
    fn hooks_path = "hooksPath"() -> std::path::PathBuf;
    fn set_enabled = "setEnabled"(name: &'a str, enabled: bool) -> ();
});

record_write_port!(MaintenancePort, "maintenance", {
    fn write_commit_graph = "writeCommitGraph"(write: &'a CommitGraphWriteOptions) -> ();
    fn has_commit_graph = "hasCommitGraph"() -> CommitGraphInfo;
    fn gc = "gc"(gc: &'a GcOptions) -> ();
});

/// Wraps an optional write port.
fn wrap_write<P: ?Sized>(port: Option<&Arc<P>>, rec: &Arc<Recorder>) -> Option<Arc<Rec<P>>> {
    port.map(|inner| {
        Arc::new(Rec {
            inner: Arc::clone(inner),
            rec: Arc::clone(rec),
        })
    })
}

fn wrap<P: ?Sized>(port: &Arc<P>, rec: &Arc<Recorder>) -> Arc<Rec<P>> {
    Arc::new(Rec {
        inner: Arc::clone(port),
        rec: Arc::clone(rec),
    })
}

/// `engine` with every port recorded by `rec` (TS `recordEngine`). Return values (including
/// result streams) pass through; `capabilities` and the disposer are forwarded as they are.
pub fn record_engine(engine: GitEngine, rec: &Arc<Recorder>) -> GitEngine {
    GitEngine {
        discovery: wrap(&engine.discovery, rec),
        graph: wrap(&engine.graph, rec),
        log: wrap(&engine.log, rec),
        refs: wrap(&engine.refs, rec),
        status: wrap(&engine.status, rec),
        diff: wrap(&engine.diff, rec),
        blob: wrap(&engine.blob, rec),
        history: wrap(&engine.history, rec),
        config: wrap(&engine.config, rec),
        working_tree: wrap_write(engine.working_tree.as_ref(), rec).map(|p| p as Arc<_>),
        commit: wrap_write(engine.commit.as_ref(), rec).map(|p| p as Arc<_>),
        branch: wrap_write(engine.branch.as_ref(), rec).map(|p| p as Arc<_>),
        tag: wrap_write(engine.tag.as_ref(), rec).map(|p| p as Arc<_>),
        stash: wrap_write(engine.stash.as_ref(), rec).map(|p| p as Arc<_>),
        reset: wrap_write(engine.reset.as_ref(), rec).map(|p| p as Arc<_>),
        revert: wrap_write(engine.revert.as_ref(), rec).map(|p| p as Arc<_>),
        ref_update: wrap_write(engine.ref_update.as_ref(), rec).map(|p| p as Arc<_>),
        worktree: wrap_write(engine.worktree.as_ref(), rec).map(|p| p as Arc<_>),
        submodule: wrap_write(engine.submodule.as_ref(), rec).map(|p| p as Arc<_>),
        hooks: wrap_write(engine.hooks.as_ref(), rec).map(|p| p as Arc<_>),
        maintenance: wrap_write(engine.maintenance.as_ref(), rec).map(|p| p as Arc<_>),
        ..engine
    }
}
