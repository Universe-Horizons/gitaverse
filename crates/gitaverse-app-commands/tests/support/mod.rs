//! Test support of the command pipeline's integration tests: the configurable probe handler
//! (port of `commands/__fixtures__/handlers.ts`) and the Rust stand-ins for the TS spies
//! (`vi.spyOn`): wrappers of the store, file system and ports that count calls, observe them or
//! rewrite results.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    reason = "each test binary uses a part of the shared test support"
)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CancellationClass, CommandCategory, CommandContext,
    CommandHandler, ParamIssue, RefsTouched, RepoSnapshot, Warning,
};
use gitaverse_domain::{ChangeArea, RefName, RepositoryInfo, StatusEntry, WorkingTreeStatus};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Release, Result};
use gitaverse_ports::{
    DirEntry, DocumentStorePort, FileStat, FileSystemPort, Pathspec, RemoveOptions, StatusOptions,
    StatusPort, VersionedDocument,
};
use gitaverse_testing::{InMemoryDocumentStore, InMemoryFileSystem};
use serde_json::Value;

/// Runs `fut` to completion on the current thread (the harness's logger is thread-local).
pub fn run<T>(fut: impl Future<Output = T>) -> T {
    smol::block_on(fut)
}

/// An `AppError` with `code` (TS `AppError.create({ code, message: { key: 'k', ... } })`).
pub fn error(code: ErrorCode) -> AppError {
    AppError::new(code, Message::new("k", "f"))
}

/// The code of a failed result.
pub fn code<T: std::fmt::Debug>(r: &Result<T>) -> Option<ErrorCode> {
    r.as_ref().err().map(AppError::code)
}

type Precondition =
    Arc<dyn Fn(CommandContext, Value) -> BoxFuture<'static, Result<Vec<Warning>>> + Send + Sync>;
type Execute =
    Arc<dyn Fn(CommandContext, Value) -> BoxFuture<'static, Result<Value>> + Send + Sync>;
type Undo = Arc<
    dyn Fn(CommandContext, Value, RepoSnapshot, Value) -> BoxFuture<'static, Result<()>>
        + Send
        + Sync,
>;
type Redo = Arc<
    dyn Fn(CommandContext, Value, RepoSnapshot, Value) -> BoxFuture<'static, Result<Value>>
        + Send
        + Sync,
>;
type Schema = Arc<dyn Fn(&Value) -> std::result::Result<Value, Vec<ParamIssue>> + Send + Sync>;

/// A handler whose steps are the given callbacks (all optional; TS `probeHandler`). Parameters
/// and results are JSON; the default schema is `{ n?: number }` with other keys kept (TS
/// `z.object({ n: z.number().optional() }).passthrough()`).
#[derive(Clone)]
pub struct Probe {
    command_type: &'static str,
    undoable: bool,
    cancellable: CancellationClass,
    touches: Vec<ChangeArea>,
    refs_touched: RefsTouched,
    discards: Option<Vec<Pathspec>>,
    allow: AllowDuringOperation,
    schema: Option<Schema>,
    on_validate: Option<Arc<dyn Fn() + Send + Sync>>,
    preconditions: Option<Precondition>,
    execute: Option<Execute>,
    undo: Option<Undo>,
    redo: Option<Redo>,
}

/// A probe with the TS defaults: `branch.setUpstream`, undoable, queued-only, touching refs, no
/// refs captured, discarding nothing, executing to `"done"`.
pub fn probe() -> Probe {
    Probe {
        command_type: "branch.setUpstream",
        undoable: true,
        cancellable: CancellationClass::QueuedOnly,
        touches: vec![ChangeArea::Refs],
        refs_touched: RefsTouched::Names(Vec::new()),
        discards: None,
        allow: AllowDuringOperation::Never,
        schema: None,
        on_validate: None,
        preconditions: None,
        execute: None,
        undo: None,
        redo: None,
    }
}

/// The default probe schema.
fn default_schema(raw: &Value) -> std::result::Result<Value, Vec<ParamIssue>> {
    let Value::Object(map) = raw else {
        return Err(vec![ParamIssue::new("", "Expected object")]);
    };
    if let Some(n) = map.get("n")
        && !n.is_number()
    {
        return Err(vec![ParamIssue::new("n", "Expected number")]);
    }
    Ok(raw.clone())
}

impl Probe {
    /// The command type.
    pub fn of_type(mut self, t: &'static str) -> Self {
        self.command_type = t;
        self
    }
    /// Whether it is journaled.
    pub fn undoable(mut self, u: bool) -> Self {
        self.undoable = u;
        self
    }
    /// The cancellation class.
    pub fn cancellable(mut self, c: CancellationClass) -> Self {
        self.cancellable = c;
        self
    }
    /// The touched areas.
    pub fn touches(mut self, t: &[ChangeArea]) -> Self {
        self.touches = t.to_vec();
        self
    }
    /// The refs captured.
    pub fn refs_touched(mut self, r: RefsTouched) -> Self {
        self.refs_touched = r;
        self
    }
    /// The discarded paths.
    pub fn discards(mut self, d: &[&str]) -> Self {
        self.discards = Some(d.iter().map(|p| Pathspec::new(*p)).collect());
        self
    }
    /// The operations it may run during.
    pub fn allow(mut self, a: AllowDuringOperation) -> Self {
        self.allow = a;
        self
    }
    /// A custom schema (validation and normalisation of the raw params).
    pub fn schema(
        mut self,
        f: impl Fn(&Value) -> std::result::Result<Value, Vec<ParamIssue>> + Send + Sync + 'static,
    ) -> Self {
        self.schema = Some(Arc::new(f));
        self
    }
    /// Called on every validation (TS `onValidate`, through a `superRefine`).
    pub fn on_validate(mut self, f: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_validate = Some(Arc::new(f));
        self
    }
    /// The preconditions.
    pub fn preconditions(
        mut self,
        f: impl Fn(CommandContext, Value) -> BoxFuture<'static, Result<Vec<Warning>>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.preconditions = Some(Arc::new(f));
        self
    }
    /// The execution.
    pub fn execute(
        mut self,
        f: impl Fn(CommandContext, Value) -> BoxFuture<'static, Result<Value>> + Send + Sync + 'static,
    ) -> Self {
        self.execute = Some(Arc::new(f));
        self
    }
    /// A custom undo.
    pub fn undo(
        mut self,
        f: impl Fn(CommandContext, Value, RepoSnapshot, Value) -> BoxFuture<'static, Result<()>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.undo = Some(Arc::new(f));
        self
    }
    /// A custom redo.
    pub fn redo(
        mut self,
        f: impl Fn(CommandContext, Value, RepoSnapshot, Value) -> BoxFuture<'static, Result<Value>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.redo = Some(Arc::new(f));
        self
    }
    /// The handler.
    pub fn build(self) -> Arc<dyn AnyCommandHandler> {
        Arc::new(self)
    }
}

impl CommandHandler for Probe {
    type Params = Value;
    type Output = Value;

    fn command_type(&self) -> &str {
        self.command_type
    }
    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }
    fn undoable(&self) -> bool {
        self.undoable
    }
    fn cancellable(&self) -> CancellationClass {
        self.cancellable
    }
    fn allow_during_operation(&self) -> AllowDuringOperation {
        self.allow.clone()
    }
    fn parse_params(&self, raw: &Value) -> std::result::Result<Value, Vec<ParamIssue>> {
        if let Some(f) = &self.on_validate {
            f();
        }
        match &self.schema {
            Some(schema) => schema(raw),
            None => default_schema(raw),
        }
    }
    fn describe(&self, _p: &Value) -> Message {
        Message::new("probe", "Probe command")
    }
    fn touches(&self, _p: &Value) -> Vec<ChangeArea> {
        self.touches.clone()
    }
    fn refs_touched(&self, _p: &Value) -> RefsTouched {
        self.refs_touched.clone()
    }
    fn discards_worktree(&self, _p: &Value) -> Option<Vec<Pathspec>> {
        self.discards.clone()
    }
    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a Value,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        match &self.preconditions {
            Some(f) => f(ctx.clone(), p.clone()),
            None => Box::pin(std::future::ready(Ok(Vec::new()))),
        }
    }
    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a Value,
    ) -> BoxFuture<'a, Result<Value>> {
        match &self.execute {
            Some(f) => f(ctx.clone(), p.clone()),
            None => Box::pin(std::future::ready(Ok(Value::from("done")))),
        }
    }
    fn has_undo(&self) -> bool {
        self.undo.is_some()
    }
    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a Value,
        snapshot: &'a RepoSnapshot,
        result: &'a Value,
    ) -> BoxFuture<'a, Result<()>> {
        match &self.undo {
            Some(f) => f(ctx.clone(), p.clone(), snapshot.clone(), result.clone()),
            None => Box::pin(std::future::ready(Err(error(ErrorCode::Unsupported)))),
        }
    }
    fn has_redo(&self) -> bool {
        self.redo.is_some()
    }
    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a Value,
        snapshot: &'a RepoSnapshot,
        result: &'a Value,
    ) -> BoxFuture<'a, Result<Value>> {
        match &self.redo {
            Some(f) => f(ctx.clone(), p.clone(), snapshot.clone(), result.clone()),
            None => Box::pin(std::future::ready(Err(error(ErrorCode::Unsupported)))),
        }
    }
}

/// A ready future.
pub fn ready<T: Send + 'static>(v: T) -> BoxFuture<'static, T> {
    Box::pin(std::future::ready(v))
}

/// A ref name.
pub fn ref_name(s: &str) -> RefName {
    RefName::parse(s).unwrap()
}

// --- store wrapper -----------------------------------------------------------------------------

type ReadLinesHook = Box<dyn FnMut(usize, Result<Vec<String>>) -> Result<Vec<String>> + Send>;
type AppendHook = Arc<dyn Fn(&str) + Send + Sync>;

/// A document store that delegates to an in-memory one, observes appends and can rewrite the
/// results of `read_lines` (TS `vi.spyOn(store, ...)`).
pub struct HookedStore {
    /// The store behind.
    pub inner: Arc<InMemoryDocumentStore>,
    read_lines_calls: AtomicUsize,
    read_lines_hook: Mutex<Option<ReadLinesHook>>,
    on_append: Mutex<Option<AppendHook>>,
}

impl HookedStore {
    /// A wrapper of `inner`.
    pub fn new(inner: Arc<InMemoryDocumentStore>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            read_lines_calls: AtomicUsize::new(0),
            read_lines_hook: Mutex::new(None),
            on_append: Mutex::new(None),
        })
    }

    /// Rewrites `read_lines` results; the hook gets the 1-based call number (counted from now).
    pub fn hook_read_lines(
        &self,
        hook: impl FnMut(usize, Result<Vec<String>>) -> Result<Vec<String>> + Send + 'static,
    ) {
        self.read_lines_calls.store(0, Ordering::SeqCst);
        *self.read_lines_hook.lock().unwrap() = Some(Box::new(hook));
    }

    /// Removes the `read_lines` hook.
    pub fn unhook(&self) {
        *self.read_lines_hook.lock().unwrap() = None;
    }

    /// Observes `append_line` names.
    pub fn on_append(&self, f: impl Fn(&str) + Send + Sync + 'static) {
        *self.on_append.lock().unwrap() = Some(Arc::new(f));
    }
}

impl DocumentStorePort for HookedStore {
    fn read<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<VersionedDocument>>> {
        self.inner.read(name, opts)
    }

    fn write<'a>(
        &'a self,
        name: &'a str,
        doc: &'a Value,
        expected_version: Option<u64>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u64>> {
        self.inner.write(name, doc, expected_version, opts)
    }

    fn watch(&self, name: &str, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        self.inner.watch(name, callback)
    }

    fn append_line<'a>(
        &'a self,
        name: &'a str,
        line: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let observer = self.on_append.lock().unwrap().clone();
        if let Some(f) = observer {
            f(name);
        }
        self.inner.append_line(name, line, opts)
    }

    fn read_lines<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(async move {
            let r = self.inner.read_lines(name, opts).await;
            let n = self.read_lines_calls.fetch_add(1, Ordering::SeqCst) + 1;
            let mut hook = self.read_lines_hook.lock().unwrap();
            match hook.as_mut() {
                Some(h) => h(n, r),
                None => r,
            }
        })
    }
}

// --- file system wrapper -----------------------------------------------------------------------

type FsHook = Arc<dyn Fn(usize) + Send + Sync>;

/// A file system that delegates to an in-memory one and observes `stat` and `read_dir` calls
/// with their 1-based call number (TS `delegate(fs, { stat: ... })`).
pub struct HookedFs {
    /// The file system behind.
    pub inner: Arc<InMemoryFileSystem>,
    stats: AtomicUsize,
    read_dirs: AtomicUsize,
    on_stat: Option<FsHook>,
    on_read_dir: Option<FsHook>,
}

impl HookedFs {
    /// A wrapper of `inner` calling `on_stat` / `on_read_dir` before delegating.
    pub fn new(
        inner: Arc<InMemoryFileSystem>,
        on_stat: Option<FsHook>,
        on_read_dir: Option<FsHook>,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner,
            stats: AtomicUsize::new(0),
            read_dirs: AtomicUsize::new(0),
            on_stat,
            on_read_dir,
        })
    }

    /// `stat` calls so far.
    pub fn stats(&self) -> usize {
        self.stats.load(Ordering::SeqCst)
    }

    /// `read_dir` calls so far.
    pub fn read_dirs(&self) -> usize {
        self.read_dirs.load(Ordering::SeqCst)
    }
}

impl FileSystemPort for HookedFs {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        self.inner.read_file(path, opts)
    }
    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        self.inner.read_text(path, opts)
    }
    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.write_file_atomic(path, data, opts)
    }
    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        Box::pin(async move {
            let n = self.stats.fetch_add(1, Ordering::SeqCst) + 1;
            let r = self.inner.stat(path, opts).await;
            if let Some(f) = &self.on_stat {
                f(n);
            }
            r
        })
    }
    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        Box::pin(async move {
            let n = self.read_dirs.fetch_add(1, Ordering::SeqCst) + 1;
            if let Some(f) = &self.on_read_dir {
                f(n);
            }
            self.inner.read_dir(path, opts).await
        })
    }
    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.inner.mkdirp(path, opts)
    }
    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.remove(path, remove, opts)
    }
    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        self.inner.realpath(path, opts)
    }
    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.rename(from, to, opts)
    }
    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        self.inner.exists(path, opts)
    }
}

// --- status wrapper ----------------------------------------------------------------------------

type EntriesMap = Arc<dyn Fn(Vec<StatusEntry>) -> Vec<StatusEntry> + Send + Sync>;

/// A status port whose entries are rewritten (TS contexts with a replaced `status` port).
pub struct MappedStatus {
    inner: Arc<dyn StatusPort>,
    map: EntriesMap,
}

impl MappedStatus {
    /// `inner` with its entries passed through `map`.
    pub fn wrap(
        inner: Arc<dyn StatusPort>,
        map: impl Fn(Vec<StatusEntry>) -> Vec<StatusEntry> + Send + Sync + 'static,
    ) -> Arc<dyn StatusPort> {
        Arc::new(Self {
            inner,
            map: Arc::new(map),
        })
    }
}

impl StatusPort for MappedStatus {
    fn status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        Box::pin(async move {
            let mut st = self.inner.status(repo, status, opts).await?;
            st.entries = (self.map)(std::mem::take(&mut st.entries));
            Ok(st)
        })
    }
}
