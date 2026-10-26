//! Shared plumbing of the CLI read engine: the dependencies every port adapter uses, command
//! construction, buffered and streamed execution, and the engine's own error constructors. Port
//! of `read/internal/context.ts`.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;

use futures_lite::StreamExt;
use futures_lite::future::{or, poll_fn};
use gitaverse_domain::RepositoryInfo;
use gitaverse_git_exec::{
    GitCommand, GitCommandBuilder, GitInstallation, GitOutput, GitRunner, RunOptions,
};
use gitaverse_git_parsers::{FormatCapabilities, GitVersion as FormatGitVersion, StreamingParser};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, MessageParam, Result,
    ResultStream, StreamSummary,
};
use gitaverse_ports::{ClockPort, FileSystemPort, GitCapabilities};

use crate::pool::ObjectPool;

/// Creates (or returns) the object pool of a repository.
pub type PoolSource = Arc<dyn Fn(&RepositoryInfo) -> Arc<dyn ObjectPool> + Send + Sync>;

/// Everything a port adapter of the read engine needs.
#[derive(Clone)]
pub struct ReadContext {
    /// The git installation commands are built for.
    pub installation: GitInstallation,
    /// Installation capabilities with the engine's overrides applied.
    pub caps: GitCapabilities,
    /// Runs the commands (a `GitExecutor` or a decorated runner).
    pub executor: Arc<dyn GitRunner>,
    /// Repository files (operation state, discovery).
    pub fs: Arc<dyn FileSystemPort>,
    /// The engine's clock.
    pub clock: Arc<dyn ClockPort>,
    pool: PoolSource,
}

impl std::fmt::Debug for ReadContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadContext")
            .field("caps", &self.caps)
            .finish_non_exhaustive()
    }
}

/// The pool of a context built without one ([`ReadContext::without_pool`]).
struct NoPool;

fn no_pool() -> AppError {
    AppError::internal("this read context has no object pool")
}

impl ObjectPool for NoPool {
    fn info<'a>(
        &'a self,
        _spec: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<gitaverse_git_exec::ObjectInfo>> {
        Box::pin(std::future::ready(Err(no_pool())))
    }

    fn read<'a>(
        &'a self,
        _spec: &'a str,
        _read: gitaverse_git_exec::ObjectReadOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<gitaverse_git_exec::ObjectContent>> {
        Box::pin(std::future::ready(Err(no_pool())))
    }

    fn dispose(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

impl ReadContext {
    /// A context whose object pools come from `pool` (called for every lookup; the engine's
    /// source caches one pool per worktree).
    pub fn new(
        installation: GitInstallation,
        caps: GitCapabilities,
        executor: Arc<dyn GitRunner>,
        fs: Arc<dyn FileSystemPort>,
        clock: Arc<dyn ClockPort>,
        pool: PoolSource,
    ) -> Self {
        Self {
            installation,
            caps,
            executor,
            fs,
            clock,
            pool,
        }
    }

    /// A context for modules that never read objects (TS `pool() { invariant(false) }`): every
    /// pool request fails with `Internal`.
    pub fn without_pool(
        installation: GitInstallation,
        caps: GitCapabilities,
        executor: Arc<dyn GitRunner>,
        fs: Arc<dyn FileSystemPort>,
        clock: Arc<dyn ClockPort>,
    ) -> Self {
        let none: Arc<dyn ObjectPool> = Arc::new(NoPool);
        Self::new(
            installation,
            caps,
            executor,
            fs,
            clock,
            Arc::new(move |_| Arc::clone(&none)),
        )
    }

    /// The object pool of `repo`.
    pub fn pool(&self, repo: &RepositoryInfo) -> Arc<dyn ObjectPool> {
        (self.pool)(repo)
    }

    /// The capability facts the parsers' format strings depend on.
    pub fn format_caps(&self) -> FormatCapabilities {
        format_caps(&self.caps)
    }
}

/// The parsers' view of `caps` (`FormatSpec` takes a structural subset of `GitCapabilities`).
pub fn format_caps(caps: &GitCapabilities) -> FormatCapabilities {
    FormatCapabilities {
        version: FormatGitVersion {
            major: caps.version.major,
            minor: caps.version.minor,
            patch: caps.version.patch,
            raw: caps.version.raw.clone(),
        },
        ahead_behind_format: caps.ahead_behind_format,
    }
}

/// A read-only command for `repo` (`None`: outside any repository): `GIT_OPTIONAL_LOCKS=0`,
/// killed on cancellation.
pub fn read_command(ctx: &ReadContext, repo: Option<&RepositoryInfo>) -> GitCommandBuilder {
    GitCommandBuilder::new(repo, &ctx.installation).read_only()
}

/// A command that may write (`init`, `config` set/unset); cancellation is `queued-only`.
pub fn write_command(ctx: &ReadContext, repo: Option<&RepositoryInfo>) -> GitCommandBuilder {
    GitCommandBuilder::new(repo, &ctx.installation)
}

/// `Err` with the cancellation reason (`Cancelled` or `Timeout`) when `opts.cancel` is already
/// cancelled (TS `abortedResult`).
///
/// # Errors
///
/// The token's reason.
pub fn aborted_result(opts: &CallOptions) -> Result<()> {
    opts.cancel.check()
}

/// Builds and runs `b`, buffering stdout.
///
/// # Errors
///
/// The cancellation reason when `opts` is already cancelled, `InvalidArgument` when the builder
/// refused a value, else the executor's error.
pub async fn run_git(
    ctx: &ReadContext,
    b: &GitCommandBuilder,
    opts: &CallOptions,
) -> Result<GitOutput> {
    run_git_with(ctx, b, RunOptions::default(), opts).await
}

/// [`run_git`] with explicit limits (`max_stdout_bytes`).
///
/// # Errors
///
/// As [`run_git`].
pub async fn run_git_with(
    ctx: &ReadContext,
    b: &GitCommandBuilder,
    limits: RunOptions,
    opts: &CallOptions,
) -> Result<GitOutput> {
    aborted_result(opts)?;
    let cmd = b.try_build()?;
    ctx.executor.run(&cmd, limits, opts).await
}

/// Lossy UTF-8 decoding of git output.
pub fn decode_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Non-empty lines of `text` (LF or CRLF separated).
pub fn lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .filter(|l| !l.is_empty())
        .collect()
}

/// An `AppError` raised by the read engine itself (not classified from git's stderr). `key` is
/// the full message key (`error.readEngine.<area>`; [`read_engine_error!`](crate::read_engine_error)
/// adds the prefix), `params` fill the fallback's placeholders.
pub fn engine_error(
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
    params: Vec<(&'static str, MessageParam)>,
) -> AppError {
    let mut message = Message::new(key, fallback);
    for (name, value) in params {
        message = message.with_param(name, value);
    }
    AppError::new(code, message)
}

/// Builds an engine error with the key `error.readEngine.<key>`:
/// `read_engine_error!(ErrorCode::NotFound, "commit.missing", "The commit {oid} does not exist.", oid = oid.as_str())`.
#[macro_export]
macro_rules! read_engine_error {
    ($code:expr, $key:literal, $fallback:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::internal::engine_error(
            $code,
            concat!("error.readEngine.", $key),
            $fallback,
            vec![$((stringify!($name), $crate::internal::param($value))),*],
        )
    };
}

/// A message parameter (used by [`read_engine_error!`](crate::read_engine_error)).
pub fn param(value: impl Into<MessageParam>) -> MessageParam {
    value.into()
}

/// True for the errors a caller asked for (cancellation, deadline), which must always
/// propagate.
pub fn is_abort(e: &AppError) -> bool {
    matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout)
}

/// Maps a parsed record to a stream item; `None` drops it (client-side filtering).
pub type RecordMap<T, U> = Box<dyn FnMut(T) -> Option<U> + Send>;

/// Replaces a git failure: `Some(result)` becomes the completion (e.g. an unborn HEAD read as an
/// empty history). The second argument is the number of items already pushed.
pub type GitErrorHook = Box<dyn FnOnce(&AppError, u64) -> Option<Result<StreamSummary>> + Send>;

/// How [`stream_parsed`] turns parsed records into stream items.
pub struct StreamPipeline<T, U> {
    /// Maps a record to an item; `None` drops it.
    pub map: RecordMap<T, U>,
    /// Items to drop after mapping (client-side `skip`).
    pub skip: Option<u64>,
    /// Stop (and kill git) after this many items (client-side `limit`).
    pub limit: Option<u64>,
    /// Called when git fails.
    pub on_git_error: Option<GitErrorHook>,
}

impl<T, U> std::fmt::Debug for StreamPipeline<T, U> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamPipeline")
            .field("skip", &self.skip)
            .field("limit", &self.limit)
            .field("on_git_error", &self.on_git_error.is_some())
            .finish_non_exhaustive()
    }
}

impl<T, U> StreamPipeline<T, U> {
    /// A pipeline mapping with `map`, without skip, limit or error hook.
    pub fn new(map: impl FnMut(T) -> Option<U> + Send + 'static) -> Self {
        Self {
            map: Box::new(map),
            skip: None,
            limit: None,
            on_git_error: None,
        }
    }
}

impl<R: 'static> StreamPipeline<R, R> {
    /// A pipeline passing every record through.
    pub fn identity() -> Self {
        Self::new(Some)
    }
}

fn summary(count: u64) -> StreamSummary {
    StreamSummary {
        count,
        partial: false,
    }
}

fn reason_of(token: &CancellationToken) -> AppError {
    token.reason().unwrap_or_else(AppError::cancelled)
}

/// What [`stream_parsed`] tracks while pushing items.
struct Emitter<T, U> {
    pipeline: StreamPipeline<T, U>,
    count: u64,
    skipped: u64,
    full: bool,
}

impl<T, U: Send + 'static> Emitter<T, U> {
    async fn emit(
        &mut self,
        records: Vec<T>,
        push: &gitaverse_kernel::Pusher<U>,
        token: &CancellationToken,
    ) {
        for record in records {
            if self.full || token.is_cancelled() {
                return;
            }
            let Some(item) = (self.pipeline.map)(record) else {
                continue;
            };
            if self.pipeline.skip.is_some_and(|skip| self.skipped < skip) {
                self.skipped += 1;
                continue;
            }
            push.push(item).await;
            self.count += 1;
            if self.pipeline.limit.is_some_and(|limit| self.count >= limit) {
                self.full = true;
            }
        }
    }
}

/// Runs a command and streams its parsed output as a back-pressured, cancellable
/// [`ResultStream`]. The command is built and spawned lazily, on the first poll.
///
/// Cancellation ([`ResultStream::cancel`], dropping the stream, `opts.cancel`) kills git (read
/// commands are kill-class). A parse error stops the stream with `ParseError`; a git failure
/// with the classified error (both carry `partial` when items were already delivered). Reaching
/// `limit` stops git early and completes successfully.
pub fn stream_parsed<P, U, B>(
    ctx: &ReadContext,
    build: B,
    parser: P,
    pipeline: StreamPipeline<P::Record, U>,
    opts: &CallOptions,
) -> ResultStream<U>
where
    P: StreamingParser + Send + 'static,
    P::Record: Send + 'static,
    U: Send + 'static,
    B: FnOnce() -> Result<GitCommand> + Send + 'static,
{
    let executor = Arc::clone(&ctx.executor);
    let base = opts.clone();
    ResultStream::with_cancel(
        move |push, token| async move {
            let mut parser = parser;
            let cmd = build()?;
            if token.is_cancelled() {
                return Err(reason_of(&token));
            }
            if pipeline.limit == Some(0) {
                return Ok(summary(0));
            }
            let call = CallOptions {
                cancel: token.clone(),
                ..base
            };
            let git = executor.stream(&cmd, &call);
            let mut stdout = git.stdout;
            let done = git.done;
            drop(git.stderr);
            drop(git.stdin);
            let mut out = Emitter {
                pipeline,
                count: 0,
                skipped: 0,
                full: false,
            };
            while let Some(chunk) = stdout.next().await {
                let records = parser.push(&chunk);
                out.emit(records, &push, &token).await;
                if out.full || token.is_cancelled() || parser.error().is_some() {
                    // Cancelling stdout kills the read-only git process (also when git already
                    // closed stdout but has not exited yet).
                    stdout.cancel();
                    break;
                }
            }
            if token.is_cancelled() {
                return Err(reason_of(&token));
            }
            if let Some(e) = parser.error() {
                return Err(e.clone());
            }
            if out.full {
                return Ok(summary(out.count));
            }
            // `done` settles with the classified failure (stdout's own completion would carry
            // the chunk count as `partial`, which says nothing about the records delivered).
            if let Err(e) = done.await {
                let replaced = out
                    .pipeline
                    .on_git_error
                    .take()
                    .and_then(|hook| hook(&e, out.count));
                return replaced.unwrap_or(Err(e));
            }
            let tail = parser.end()?;
            out.emit(tail, &push, &token).await;
            if token.is_cancelled() {
                return Err(reason_of(&token));
            }
            Ok(summary(out.count))
        },
        &opts.cancel,
    )
}

/// A stream that completes at once with `result` (validation failures, empty walks).
pub fn settled_stream<T: Send + 'static>(result: Result<StreamSummary>) -> ResultStream<T> {
    ResultStream::new(move |_push, _token| std::future::ready(result))
}

/// Runs `task` over `items` with at most `limit` in flight, keeping input order in the output.
/// Stops starting new tasks after the first `Err` and returns it. No task is spawned: the
/// workers run inside the returned future.
///
/// # Errors
///
/// The first error a task returned.
pub async fn map_limit<'a, A, B, F, Fut>(items: &'a [A], limit: usize, task: F) -> Result<Vec<B>>
where
    F: Fn(&'a A, usize) -> Fut,
    Fut: Future<Output = Result<B>>,
{
    struct Shared<B> {
        next: usize,
        failure: Option<AppError>,
        out: Vec<Option<B>>,
    }
    let shared = Mutex::new(Shared {
        next: 0,
        failure: None,
        out: (0..items.len()).map(|_| None).collect(),
    });
    let lock = || shared.lock().unwrap_or_else(PoisonError::into_inner);
    let worker = || async {
        loop {
            let index = {
                let mut s = lock();
                if s.failure.is_some() || s.next >= items.len() {
                    return;
                }
                s.next += 1;
                s.next - 1
            };
            let Some(item) = items.get(index) else {
                return;
            };
            let result = task(item, index).await;
            let mut s = lock();
            match result {
                Ok(value) => {
                    if let Some(slot) = s.out.get_mut(index) {
                        *slot = Some(value);
                    }
                }
                Err(e) => {
                    if s.failure.is_none() {
                        s.failure = Some(e);
                    }
                    return;
                }
            }
        }
    };
    let count = limit.min(items.len()).max(1);
    let workers: Vec<_> = (0..count).map(|_| Box::pin(worker())).collect();
    join_all(workers).await;
    let s = shared.into_inner().unwrap_or_else(PoisonError::into_inner);
    if let Some(e) = s.failure {
        return Err(e);
    }
    s.out
        .into_iter()
        .map(|v| v.ok_or_else(|| AppError::internal("map_limit: a task result is missing")))
        .collect()
}

/// Polls every future until all are done (no spawning).
pub(crate) async fn join_all<F: Future<Output = ()>>(futures: Vec<Pin<Box<F>>>) {
    let mut pending: Vec<Option<Pin<Box<F>>>> = futures.into_iter().map(Some).collect();
    poll_fn(|cx| {
        let mut all_done = true;
        for slot in &mut pending {
            if let Some(f) = slot {
                if f.as_mut().poll(cx).is_ready() {
                    *slot = None;
                } else {
                    all_done = false;
                }
            }
        }
        if all_done {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
}

/// A [`ResultStream`] over a source stream created on the first poll by `open` (which may fail
/// before any record, e.g. while resolving revisions). `open` receives the call options with
/// the outer stream's token; records and the outcome are forwarded, and cancelling the outer
/// stream cancels the source.
pub fn forward_stream<T, F, Fut>(open: F, opts: &CallOptions) -> ResultStream<T>
where
    T: Send + 'static,
    F: FnOnce(CallOptions) -> Fut + Send + 'static,
    Fut: Future<Output = Result<ResultStream<T>>> + Send + 'static,
{
    let base = opts.clone();
    ResultStream::with_cancel(
        move |push, token| async move {
            let call = CallOptions {
                cancel: token.clone(),
                ..base
            };
            let mut source = open(call).await?;
            if token.is_cancelled() {
                source.cancel();
                return Err(reason_of(&token));
            }
            let mut count: u64 = 0;
            loop {
                let next = or(async { Some(source.next().await) }, async {
                    token.cancelled().await;
                    None
                })
                .await;
                match next {
                    Some(Some(item)) => {
                        push.push(item).await;
                        count += 1;
                        if token.is_cancelled() {
                            break;
                        }
                    }
                    Some(None) | None => break,
                }
            }
            if token.is_cancelled() {
                source.cancel();
                return Err(reason_of(&token));
            }
            source.completion().await.map(|_| StreamSummary {
                count,
                partial: false,
            })
        },
        &opts.cancel,
    )
}
