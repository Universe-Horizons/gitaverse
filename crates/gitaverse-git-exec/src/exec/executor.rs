//! [`GitExecutor`]: runs a [`GitCommand`] through the scheduler and the process spawner, with
//! timeouts, cancellation classes and stderr classification (architecture.md §9.2, §10, §11).
//! Port of `exec/executor.ts`.
//!
//! # No spawned tasks
//!
//! Each invocation is a shared state machine (the *driver*: wait for a scheduler slot, spawn,
//! drain stderr, collect stdout, wait for the exit, map the outcome). It is advanced by whoever
//! awaits one of its handles — the `run` future, or a [`GitStream`]'s `stdout`, `stderr`,
//! `stdin` writes and `done` — and wakes all of them, so no task is spawned and the host's
//! executor drives everything. Timers and cancellation tokens act through callbacks (killing the
//! process at once) and then wake the handles.
//!
//! Dropping every handle of a running invocation drops the driver: a `Kill` command's process
//! tree is killed, a `Cooperative` one is asked to terminate, and a `QueuedOnly` one is left to
//! finish on its own; its scheduler slot is released at once.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use futures_lite::Stream;
use futures_lite::future::{or, poll_fn};
use gitaverse_kernel::{
    AppError, BoxFuture, BoxStream, CallOptions, CancellationToken, Completion, ErrorCode,
    LinkedToken, Message, Metrics, Priority, Release, Result, ResultStream, StreamSummary,
    TimeoutToken,
};
use gitaverse_ports::{
    ChildControl, ClockPort, KillMode, ProcessExit, ProcessSpawnerPort, ProcessSpec, ProcessStdin,
};
use serde::Serialize;

use super::scheduler::{Acquire, ProcessScheduler, SchedulerKey};
use super::text_queue::{TextQueue, TextTail, Utf8Stream, concat_bytes};
use super::wake::{WakerSet, lock, next_id};
use crate::command::{CancelMode, GitCommand, validate_command};
use crate::errors::StderrClassifier;

/// Result of [`GitExecutor::run`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOutput {
    /// Standard output.
    pub stdout: Vec<u8>,
    /// Decoded stderr (UTF-8, lossy); the last 256 KiB when longer.
    pub stderr: String,
    /// The (expected) exit code.
    pub exit_code: i32,
    /// From spawn to exit (monotonic clock).
    #[serde(rename = "durationMs", serialize_with = "as_millis")]
    pub duration: Duration,
}

/// Outcome of a streamed command (stdout went to the stream).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOutputMeta {
    /// The (expected) exit code.
    pub exit_code: i32,
    /// From spawn to exit (monotonic clock).
    #[serde(rename = "durationMs", serialize_with = "as_millis")]
    pub duration: Duration,
    /// Decoded stderr tail (the last 256 KiB).
    pub stderr: String,
}

fn as_millis<S: serde::Serializer>(d: &Duration, s: S) -> std::result::Result<S::Ok, S::Error> {
    s.serialize_u128(d.as_millis())
}

/// Options of [`GitExecutor::run`] beyond the [`CallOptions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RunOptions {
    /// Upper bound of buffered stdout (default 256 MiB). Beyond it the process is killed and
    /// the call fails with `Io` (detail `reason: outputTooLarge`); use `stream()` for big
    /// output.
    pub max_stdout_bytes: Option<usize>,
}

/// What decorators and consumers depend on: anything that runs and streams git commands.
pub trait GitRunner: Send + Sync {
    /// Runs `cmd` to completion, buffering stdout.
    ///
    /// # Errors
    ///
    /// As [`GitExecutor::run`].
    fn run<'a>(
        &'a self,
        cmd: &'a GitCommand,
        limits: RunOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitOutput>>;

    /// Starts `cmd` and exposes its output as it arrives.
    fn stream(&self, cmd: &GitCommand, opts: &CallOptions) -> GitStream;
}

/// Dependencies of [`GitExecutor`].
#[derive(Clone)]
pub struct GitExecutorDeps {
    /// Starts the processes.
    pub spawner: Arc<dyn ProcessSpawnerPort>,
    /// The global process budget.
    pub scheduler: ProcessScheduler,
    /// Deadlines, durations and the retry delay.
    pub clock: Arc<dyn ClockPort>,
    /// Spawn, failure and retry counters.
    pub metrics: Arc<dyn Metrics>,
    /// Maps failed invocations to errors.
    pub classifier: Arc<StderrClassifier>,
    /// Delay before the single retry of a read-only command on `IndexLocked` (default 100 ms).
    pub index_lock_retry_delay: Option<Duration>,
    /// After the process exited, how long to keep reading pipes that a lingering grandchild
    /// still holds open (default 2000 ms).
    pub exit_grace: Option<Duration>,
}

impl std::fmt::Debug for GitExecutorDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitExecutorDeps")
            .field("scheduler", &self.scheduler)
            .field("index_lock_retry_delay", &self.index_lock_retry_delay)
            .field("exit_grace", &self.exit_grace)
            .finish_non_exhaustive()
    }
}

const STDERR_KEEP_BYTES: usize = 256 * 1024;
const STDERR_QUEUE_BYTES: usize = 1024 * 1024;
const DEFAULT_MAX_STDOUT: usize = 256 * 1024 * 1024;
const STDOUT_TAIL_BYTES: usize = 4096;

struct ExecInner {
    spawner: Arc<dyn ProcessSpawnerPort>,
    scheduler: ProcessScheduler,
    clock: Arc<dyn ClockPort>,
    metrics: Arc<dyn Metrics>,
    classifier: Arc<StderrClassifier>,
    retry_delay: Duration,
    grace: Duration,
}

/// Runs git commands.
///
/// Every call validates the command again (`InvalidArgument` without spawning), waits for a
/// scheduler slot at `opts.priority` (default `Visible`), spawns without a shell, enforces the
/// command's deadline (`cmd.timeout` from spawn, `opts.timeout` from the call), and maps the
/// exit status: an expected exit code is success, anything else goes through the
/// [`StderrClassifier`].
///
/// Cancellation (`opts.cancel`): while queued the command never spawns and the call returns
/// `Cancelled`; while running it follows `cmd.cancellable` (`Kill` kills the process tree and
/// returns `Cancelled`; `Cooperative` asks git to terminate; `QueuedOnly` lets it finish and
/// returns the real outcome). Timeouts always kill and return `Timeout`.
///
/// A read-only command that fails with `IndexLocked` is retried once after a short delay.
#[derive(Clone)]
pub struct GitExecutor {
    inner: Arc<ExecInner>,
}

impl std::fmt::Debug for GitExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitExecutor")
            .field("retry_delay", &self.inner.retry_delay)
            .field("grace", &self.inner.grace)
            .finish_non_exhaustive()
    }
}

impl GitExecutor {
    /// An executor over `deps`.
    pub fn new(deps: GitExecutorDeps) -> Self {
        Self {
            inner: Arc::new(ExecInner {
                spawner: deps.spawner,
                scheduler: deps.scheduler,
                clock: deps.clock,
                metrics: deps.metrics,
                classifier: deps.classifier,
                retry_delay: deps
                    .index_lock_retry_delay
                    .unwrap_or(Duration::from_millis(100)),
                grace: deps.exit_grace.unwrap_or(Duration::from_millis(2000)),
            }),
        }
    }

    /// Runs `cmd` to completion, buffering stdout.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (rejected command), `GitNotFound` (missing executable), `Cancelled`,
    /// `Timeout`, `Io` (spawn failure or `max_stdout_bytes` exceeded) or the classified git
    /// failure.
    pub async fn run(
        &self,
        cmd: &GitCommand,
        limits: RunOptions,
        opts: &CallOptions,
    ) -> Result<GitOutput> {
        let first = self.run_once(cmd, limits, opts).await;
        match &first {
            Err(e) if e.code() == ErrorCode::IndexLocked && cmd.read_only => {}
            _ => return first,
        }
        self.inner
            .metrics
            .counter("git.retry", &[("reason", "indexLock")])
            .inc();
        sleep(&*self.inner.clock, self.inner.retry_delay, &opts.cancel).await?;
        self.run_once(cmd, limits, opts).await
    }

    /// Starts `cmd` and exposes its output as it arrives. Scheduling begins immediately (the
    /// request is queued before this returns); `done` settles once the process exited (even if
    /// stdout is never iterated, as long as git is not blocked on a full pipe).
    pub fn stream(&self, cmd: &GitCommand, opts: &CallOptions) -> GitStream {
        let inv = Invocation::start(&self.inner, cmd, opts, StdoutMode::Stream);
        // An external cancellation also releases stdout when it was never iterated.
        let weak = Arc::downgrade(&inv);
        let watch = opts.cancel.on_cancel(move |reason| {
            if let Some(inv) = weak.upgrade() {
                inv.abandon(reason);
            }
        });
        inv.keep_until_settled(watch);
        GitStream {
            stdout: GitStdout::new(&inv, &opts.cancel),
            stderr: GitStderr {
                inv: Arc::clone(&inv),
                id: next_id(),
            },
            stdin: GitStdin {
                inv: Arc::clone(&inv),
            },
            done: GitDone::new(inv),
        }
    }

    async fn run_once(
        &self,
        cmd: &GitCommand,
        limits: RunOptions,
        opts: &CallOptions,
    ) -> Result<GitOutput> {
        let limit = limits.max_stdout_bytes.unwrap_or(DEFAULT_MAX_STDOUT);
        let inv = Invocation::start(&self.inner, cmd, opts, StdoutMode::Buffer { limit });
        let meta = GitDone::new(Arc::clone(&inv)).await?;
        let stdout = lock(&inv.state).stdout_buffer.take().unwrap_or_default();
        Ok(GitOutput {
            stdout,
            stderr: meta.stderr,
            exit_code: meta.exit_code,
            duration: meta.duration,
        })
    }
}

impl GitRunner for GitExecutor {
    fn run<'a>(
        &'a self,
        cmd: &'a GitCommand,
        limits: RunOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitOutput>> {
        Box::pin(GitExecutor::run(self, cmd, limits, opts))
    }

    fn stream(&self, cmd: &GitCommand, opts: &CallOptions) -> GitStream {
        GitExecutor::stream(self, cmd, opts)
    }
}

/// Waits `delay` on `clock` unless `cancel` is cancelled first (then its reason).
async fn sleep(clock: &dyn ClockPort, delay: Duration, cancel: &CancellationToken) -> Result<()> {
    let fired: Arc<(AtomicBool, Mutex<Option<Waker>>)> = Arc::default();
    let signal = Arc::clone(&fired);
    let timer = clock.set_timeout(
        delay,
        Box::new(move || {
            signal.0.store(true, Ordering::SeqCst);
            let waker = lock(&signal.1).take();
            if let Some(waker) = waker {
                waker.wake();
            }
        }),
    );
    let wait = poll_fn(|cx| {
        if fired.0.load(Ordering::SeqCst) {
            return Poll::Ready(Ok(()));
        }
        *lock(&fired.1) = Some(cx.waker().clone());
        if fired.0.load(Ordering::SeqCst) {
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        }
    });
    let cancelled = cancel.cancelled();
    let result = or(wait, async move { Err(cancelled.await) }).await;
    drop(timer);
    result
}

/// Live view of a streamed command.
///
/// Every handle advances the invocation when awaited, so awaiting any one of them (typically
/// `stdout` and then `done`) is enough.
#[derive(Debug)]
pub struct GitStream {
    /// stdout chunks. Iterate it (or cancel it): an unread pipe eventually blocks git. Its
    /// completion mirrors `done`. Cancelling (or dropping it before its end) kills a `Kill`
    /// command; other classes keep running with their output discarded.
    pub stdout: GitStdout,
    /// Decoded stderr chunks as they arrive (hook output, progress); optional to consume.
    pub stderr: GitStderr,
    /// Stdin of an `interactive_stdin()` command (a no-op writer otherwise).
    pub stdin: GitStdin,
    /// The command's outcome; settles after the process exited.
    pub done: GitDone,
}

/// The stdout of a [`GitStream`]: a stream of chunks with a [`completion`](Self::completion).
pub struct GitStdout {
    inner: ResultStream<Vec<u8>>,
    inv: Arc<Invocation>,
    ended: bool,
}

impl std::fmt::Debug for GitStdout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitStdout")
            .field("ended", &self.ended)
            .finish_non_exhaustive()
    }
}

impl GitStdout {
    fn new(inv: &Arc<Invocation>, cancel: &CancellationToken) -> Self {
        let producer_inv = Arc::clone(inv);
        let inner = ResultStream::with_cancel(
            move |push, token| async move {
                let inv = producer_inv;
                let weak = Arc::downgrade(&inv);
                let watch = token.on_cancel(move |reason| {
                    if let Some(inv) = weak.upgrade() {
                        inv.abandon(reason);
                    }
                });
                let participant = Participant::new(&inv);
                poll_fn(|cx| participant.poll_started(cx)).await?;
                let mut count: u64 = 0;
                loop {
                    let next = or(
                        async { Some(poll_fn(|cx| participant.poll_pipe(cx)).await) },
                        async {
                            token.cancelled().await;
                            None
                        },
                    )
                    .await;
                    match next {
                        Some(Some(chunk)) => {
                            push.push(chunk).await;
                            count += 1;
                        }
                        Some(None) => break,
                        None => return Err(token.reason().unwrap_or_else(AppError::cancelled)),
                    }
                }
                drop(watch);
                drop(participant);
                GitDone::new(inv).await.map(|_| StreamSummary {
                    count,
                    partial: false,
                })
            },
            cancel,
        );
        Self {
            inner,
            inv: Arc::clone(inv),
            ended: false,
        }
    }

    /// Stops consuming: kills a `Kill` command, drains the output of other classes, and makes
    /// the completion `Cancelled` (unless it had completed); idempotent.
    pub fn cancel(&self) {
        self.inv.abandon(&AppError::cancelled());
        self.inner.cancel();
    }

    /// The outcome of the stream: the chunk count, or the command's error (with `partial`).
    pub fn completion(&self) -> Completion<Vec<u8>> {
        self.inner.completion()
    }
}

impl Stream for GitStdout {
    type Item = Vec<u8>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Vec<u8>>> {
        let poll = Pin::new(&mut self.inner).poll_next(cx);
        if let Poll::Ready(None) = poll {
            self.ended = true;
        }
        poll
    }
}

impl Drop for GitStdout {
    fn drop(&mut self) {
        if !self.ended {
            self.inv.abandon(&AppError::cancelled());
        }
    }
}

/// The stderr of a [`GitStream`]: decoded chunks as they arrive. The backlog is bounded (1 MiB):
/// when the consumer lags, the oldest chunks are dropped.
pub struct GitStderr {
    inv: Arc<Invocation>,
    id: u64,
}

impl std::fmt::Debug for GitStderr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitStderr").finish_non_exhaustive()
    }
}

impl Stream for GitStderr {
    type Item = String;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<String>> {
        let take = |inv: &Invocation| {
            let mut state = lock(&inv.state);
            match state.stderr_queue.pop() {
                Some(text) => Poll::Ready(Some(text)),
                None if state.stderr_queue.is_finished() => Poll::Ready(None),
                None => Poll::Pending,
            }
        };
        self.inv.wakers.register(self.id, cx.waker());
        if let Poll::Ready(item) = take(&self.inv) {
            return Poll::Ready(item);
        }
        self.inv.drive();
        take(&self.inv)
    }
}

impl Drop for GitStderr {
    fn drop(&mut self) {
        self.inv.wakers.remove(self.id);
        lock(&self.inv.state).stderr_queue.discard();
    }
}

/// Writer for a command built with `interactive_stdin()`.
pub struct GitStdin {
    inv: Arc<Invocation>,
}

impl std::fmt::Debug for GitStdin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitStdin").finish_non_exhaustive()
    }
}

impl GitStdin {
    /// Writes once the process runs; resolves when flushed, or at once when the command failed
    /// to start, exited or had its stdin closed.
    pub async fn write(&self, data: &[u8]) {
        let participant = Participant::new(&self.inv);
        if poll_fn(|cx| participant.poll_started(cx)).await.is_err() {
            return;
        }
        let control = match &lock(&self.inv.state).started {
            Started::Spawned(control) => Arc::clone(control),
            Started::Pending | Started::Failed(_) => return,
        };
        let mut write = control.write_stdin(data);
        poll_fn(|cx| {
            participant.drive(cx);
            write.as_mut().poll(cx)
        })
        .await;
    }

    /// Closes stdin (EOF) once the process runs; idempotent.
    pub fn close(&self) {
        let control = {
            let mut state = lock(&self.inv.state);
            match &state.started {
                Started::Spawned(control) => Some(Arc::clone(control)),
                Started::Pending => {
                    state.close_stdin_requested = true;
                    None
                }
                Started::Failed(_) => None,
            }
        };
        if let Some(control) = control {
            control.close_stdin();
        }
    }
}

type SettleHook = Box<dyn FnOnce(&Result<GitOutputMeta>) + Send>;

/// The outcome of a streamed command, as a future (clones share the outcome).
pub struct GitDone {
    inv: Arc<Invocation>,
    id: u64,
}

impl std::fmt::Debug for GitDone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitDone")
            .field("settled", &self.is_settled())
            .finish_non_exhaustive()
    }
}

impl GitDone {
    fn new(inv: Arc<Invocation>) -> Self {
        Self { inv, id: next_id() }
    }

    /// Runs `hook` once the outcome is known (immediately if it already is), on the thread that
    /// settles it. Decorators use it to record metrics and logs without awaiting.
    pub fn on_settled(&self, hook: impl FnOnce(&Result<GitOutputMeta>) + Send + 'static) {
        let settled = {
            let mut state = lock(&self.inv.state);
            let Some(outcome) = &state.outcome else {
                state.hooks.push(Box::new(hook));
                return;
            };
            outcome.clone()
        };
        hook(&settled);
    }

    /// Whether the outcome is known (without advancing the invocation).
    pub fn is_settled(&self) -> bool {
        lock(&self.inv.state).outcome.is_some()
    }

    /// Advances the invocation once without waiting and reports whether it has settled (lets
    /// pools reap processes that exited while nobody awaited them).
    pub fn poke(&self) -> bool {
        self.inv.drive();
        self.is_settled()
    }
}

impl Clone for GitDone {
    fn clone(&self) -> Self {
        Self::new(Arc::clone(&self.inv))
    }
}

impl Future for GitDone {
    type Output = Result<GitOutputMeta>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let outcome = |inv: &Invocation| lock(&inv.state).outcome.clone();
        self.inv.wakers.register(self.id, cx.waker());
        if let Some(o) = outcome(&self.inv) {
            return Poll::Ready(o);
        }
        self.inv.drive();
        match outcome(&self.inv) {
            Some(o) => Poll::Ready(o),
            None => Poll::Pending,
        }
    }
}

impl Drop for GitDone {
    fn drop(&mut self) {
        self.inv.wakers.remove(self.id);
    }
}

/// A handle's registration in an invocation's waker set (removed on drop).
struct Participant {
    inv: Arc<Invocation>,
    id: u64,
}

impl Participant {
    fn new(inv: &Arc<Invocation>) -> Self {
        Self {
            inv: Arc::clone(inv),
            id: next_id(),
        }
    }

    fn drive(&self, cx: &Context<'_>) {
        self.inv.wakers.register(self.id, cx.waker());
        self.inv.drive();
    }

    /// Ready once the process was spawned, or with the error that prevented it.
    fn poll_started(&self, cx: &Context<'_>) -> Poll<Result<()>> {
        let check = |inv: &Invocation| match &lock(&inv.state).started {
            Started::Spawned(_) => Poll::Ready(Ok(())),
            Started::Failed(e) => Poll::Ready(Err(e.clone())),
            Started::Pending => Poll::Pending,
        };
        self.inv.wakers.register(self.id, cx.waker());
        if let Poll::Ready(r) = check(&self.inv) {
            return Poll::Ready(r);
        }
        self.inv.drive();
        check(&self.inv)
    }

    /// The next stdout chunk of a stream-mode invocation (`None` at the end of the pipe).
    fn poll_pipe(&self, cx: &mut Context<'_>) -> Poll<Option<Vec<u8>>> {
        self.drive(cx);
        let mut pipe = lock(&self.inv.stdout_pipe);
        let Some(stream) = pipe.as_mut() else {
            return Poll::Ready(None);
        };
        match stream.as_mut().poll_next(cx) {
            Poll::Ready(None) => {
                *pipe = None;
                Poll::Ready(None)
            }
            other => other,
        }
    }
}

impl Drop for Participant {
    fn drop(&mut self) {
        self.inv.wakers.remove(self.id);
    }
}

/// How the driver treats stdout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StdoutMode {
    /// `run`: the driver collects stdout itself, up to `limit` bytes.
    Buffer { limit: usize },
    /// `stream`: the pipe is handed to [`GitStdout`]; the driver drains it only once the
    /// consumer is gone.
    Stream,
}

/// Why our side ended a process early.
#[derive(Debug, Clone)]
enum Interruption {
    Timeout(Duration),
    Cancel { error: AppError, kill: bool },
    Overflow(usize),
}

enum Started {
    Pending,
    Spawned(Arc<dyn ChildControl>),
    Failed(AppError),
}

struct InvState {
    started: Started,
    interruption: Option<Interruption>,
    /// The stdout consumer is gone (stream mode): its output is drained and discarded.
    consumer_gone: bool,
    /// Abandoned (by a `Kill` command's consumer) before it was spawned: kill once spawned.
    abandon_on_spawn: Option<AppError>,
    close_stdin_requested: bool,
    stderr_queue: TextQueue,
    outcome: Option<Result<GitOutputMeta>>,
    stdout_buffer: Option<Vec<u8>>,
    hooks: Vec<SettleHook>,
    /// Registrations that live until the outcome is known.
    keep: Vec<Release>,
}

enum DriverSlot {
    Idle(Box<Driver>),
    Busy { notified: bool },
    Done,
}

/// One invocation of git, shared by its handles.
struct Invocation {
    cmd: Arc<GitCommand>,
    exec: Arc<ExecInner>,
    wakers: Arc<WakerSet>,
    state: Mutex<InvState>,
    driver: Mutex<DriverSlot>,
    stdout_pipe: Mutex<Option<BoxStream<'static, Vec<u8>>>>,
}

impl Invocation {
    /// Validates `cmd`, links the deadlines and queues the request (eagerly, as in
    /// TypeScript).
    fn start(
        exec: &Arc<ExecInner>,
        cmd: &GitCommand,
        opts: &CallOptions,
        mode: StdoutMode,
    ) -> Arc<Self> {
        let inv = Arc::new(Self {
            cmd: Arc::new(cmd.clone()),
            exec: Arc::clone(exec),
            wakers: Arc::default(),
            state: Mutex::new(InvState {
                started: Started::Pending,
                interruption: None,
                consumer_gone: false,
                abandon_on_spawn: None,
                close_stdin_requested: false,
                stderr_queue: TextQueue::new(STDERR_QUEUE_BYTES),
                outcome: None,
                stdout_buffer: None,
                hooks: Vec::new(),
                keep: Vec::new(),
            }),
            driver: Mutex::new(DriverSlot::Done),
            stdout_pipe: Mutex::new(None),
        });
        if let Err(e) = validate_command(cmd) {
            inv.settle(&Err(e));
            return inv;
        }
        let deadline = opts
            .timeout
            .map(|t| CancellationToken::with_timeout(exec.clock.as_ref(), t));
        let mut sources: Vec<&CancellationToken> = vec![&opts.cancel];
        if let Some(d) = &deadline {
            sources.push(d.token());
        }
        let linked = CancellationToken::linked(&sources);
        let acquire = exec.scheduler.acquire(
            SchedulerKey {
                repo_id: cmd.repo_id.clone(),
                priority: opts.priority.unwrap_or(Priority::Visible),
            },
            &linked,
        );
        *lock(&inv.driver) = DriverSlot::Idle(Box::new(Driver {
            phase: Phase::Queued(acquire),
            mode,
            cancellable: cmd.cancellable,
            linked,
            deadline,
            guards: Vec::new(),
            slot: None,
        }));
        inv
    }

    /// Keeps `release` registered until the outcome is known.
    fn keep_until_settled(&self, release: Release) {
        let mut state = lock(&self.state);
        if state.outcome.is_none() {
            state.keep.push(release);
            return;
        }
        drop(state);
        drop(release);
    }

    /// Advances the driver (if no one else is) with a waker that wakes every handle.
    fn drive(self: &Arc<Self>) {
        loop {
            let mut driver = {
                let mut slot = lock(&self.driver);
                match std::mem::replace(&mut *slot, DriverSlot::Busy { notified: false }) {
                    DriverSlot::Idle(driver) => driver,
                    DriverSlot::Busy { .. } => {
                        *slot = DriverSlot::Busy { notified: true };
                        return;
                    }
                    DriverSlot::Done => {
                        *slot = DriverSlot::Done;
                        return;
                    }
                }
            };
            let waker = self.wakers.waker();
            let mut cx = Context::from_waker(&waker);
            let poll = driver.poll_drive(self, &mut cx);
            let mut slot = lock(&self.driver);
            let notified = matches!(*slot, DriverSlot::Busy { notified: true });
            match poll {
                Poll::Ready(()) => {
                    *slot = DriverSlot::Done;
                    drop(slot);
                    drop(driver);
                    return;
                }
                Poll::Pending => {
                    *slot = DriverSlot::Idle(driver);
                    if !notified {
                        return;
                    }
                }
            }
        }
    }

    /// Records the outcome, runs the settle hooks and wakes every handle.
    fn settle(&self, outcome: &Result<GitOutputMeta>) {
        let (hooks, keep) = {
            let mut state = lock(&self.state);
            if state.outcome.is_some() {
                return;
            }
            if let (Started::Pending, Err(e)) = (&state.started, outcome) {
                state.started = Started::Failed(e.clone());
            }
            state.stderr_queue.end();
            state.outcome = Some(outcome.clone());
            (
                std::mem::take(&mut state.hooks),
                std::mem::take(&mut state.keep),
            )
        };
        drop(keep);
        for hook in hooks {
            hook(outcome);
        }
        self.wakers.wake_all();
    }

    /// Records the interruption (the first one wins) and kills the process.
    fn interrupt(&self, interruption: Interruption, mode: KillMode) {
        let control = {
            let mut state = lock(&self.state);
            if state.outcome.is_some() {
                // Settled: the process exited and may have been reaped; never signal it again.
                return;
            }
            if state.interruption.is_none() {
                state.interruption = Some(interruption);
            }
            match &state.started {
                Started::Spawned(control) => Some(Arc::clone(control)),
                Started::Pending | Started::Failed(_) => None,
            }
        };
        if let Some(control) = control {
            control.kill(mode);
        }
        self.wakers.wake_all();
    }

    /// The stdout consumer is gone: kill a `Kill` command, otherwise drain its output.
    fn abandon(&self, reason: &AppError) {
        let kill_now = {
            let mut state = lock(&self.state);
            if state.consumer_gone {
                return;
            }
            state.consumer_gone = true;
            let kill = self.cmd.cancellable == CancelMode::Kill;
            match &state.started {
                Started::Spawned(_) => kill,
                Started::Pending => {
                    if kill {
                        state.abandon_on_spawn = Some(reason.clone());
                    }
                    false
                }
                Started::Failed(_) => false,
            }
        };
        if kill_now {
            self.interrupt(
                Interruption::Cancel {
                    error: reason.clone(),
                    kill: true,
                },
                KillMode::Tree,
            );
        } else {
            self.wakers.wake_all();
        }
    }

    /// The linked call token (caller cancellation or call deadline) fired while running.
    fn on_cancel(&self, reason: &AppError) {
        if reason.code() == ErrorCode::Timeout {
            let ms = reason
                .details()
                .get("timeoutMs")
                .and_then(gitaverse_kernel::DetailValue::as_i64)
                .and_then(|ms| u64::try_from(ms).ok())
                .unwrap_or(0);
            self.interrupt(
                Interruption::Timeout(Duration::from_millis(ms)),
                KillMode::Tree,
            );
            return;
        }
        match self.cmd.cancellable {
            CancelMode::Kill => self.interrupt(
                Interruption::Cancel {
                    error: reason.clone(),
                    kill: true,
                },
                KillMode::Tree,
            ),
            CancelMode::Cooperative => self.interrupt(
                Interruption::Cancel {
                    error: reason.clone(),
                    kill: false,
                },
                KillMode::Graceful,
            ),
            CancelMode::QueuedOnly => {
                tracing::debug!(
                    command = ?self.cmd.redacted_argv,
                    reason = "queued-only command already running",
                    "git.cancel.ignored"
                );
            }
        }
    }
}

enum Phase {
    Queued(Acquire),
    Running(Box<Running>),
    Finished,
}

/// One spawned process and everything needed to settle its outcome.
struct Running {
    control: Arc<dyn ChildControl>,
    exit_future: Option<BoxFuture<'static, ProcessExit>>,
    exit: Option<ProcessExit>,
    stderr: Option<BoxStream<'static, Vec<u8>>>,
    decoder: Utf8Stream,
    tail: TextTail,
    /// Buffer mode only.
    stdout: Option<BoxStream<'static, Vec<u8>>>,
    chunks: Vec<Vec<u8>>,
    size: usize,
    started_at: Duration,
    grace: Option<(Release, Arc<AtomicBool>)>,
}

struct Driver {
    phase: Phase,
    mode: StdoutMode,
    cancellable: CancelMode,
    linked: LinkedToken,
    deadline: Option<TimeoutToken>,
    /// Registrations and the execution deadline, released when the outcome is known.
    guards: Vec<Box<dyn Send>>,
    /// The scheduler slot, released after the registrations.
    slot: Option<Release>,
}

fn with_command(e: AppError, cmd: &GitCommand) -> AppError {
    if e.details().command().is_some() {
        e
    } else {
        e.with_command(&cmd.redacted_argv)
    }
}

fn spawn_error(e: AppError, cmd: &GitCommand) -> AppError {
    let executable = cmd.executable.to_string_lossy();
    let path_matches = e.details().path().is_none_or(|p| p == executable);
    if e.code() == ErrorCode::NotFound && path_matches {
        return AppError::new(
            ErrorCode::GitNotFound,
            Message::new(
                "error.git.notFound",
                "The git executable {executable} was not found.",
            )
            .with_param("executable", executable.as_ref()),
        )
        .with_path(executable.as_ref())
        .with_command(&cmd.redacted_argv)
        .with_cause(&e);
    }
    with_command(e, cmd)
}

/// Lossy decoding of the last 4 KiB of the collected stdout (for the classifier).
fn decode_tail(chunks: &[Vec<u8>]) -> String {
    let mut parts: Vec<&[u8]> = Vec::new();
    let mut n = 0;
    for c in chunks.iter().rev() {
        if n >= STDOUT_TAIL_BYTES {
            break;
        }
        parts.push(c);
        n += c.len();
    }
    parts.reverse();
    let bytes = parts.concat();
    let start = bytes.len().saturating_sub(STDOUT_TAIL_BYTES);
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl Driver {
    fn poll_drive(&mut self, inv: &Arc<Invocation>, cx: &mut Context<'_>) -> Poll<()> {
        loop {
            match &mut self.phase {
                Phase::Finished => return Poll::Ready(()),
                Phase::Queued(acquire) => {
                    let slot = match Pin::new(acquire).poll(cx) {
                        Poll::Pending => return Poll::Pending,
                        Poll::Ready(Err(e)) => {
                            self.phase = Phase::Finished;
                            inv.settle(&Err(with_command(e, &inv.cmd)));
                            return Poll::Ready(());
                        }
                        Poll::Ready(Ok(slot)) => slot,
                    };
                    if let Some(reason) = self.linked.reason() {
                        drop(slot);
                        self.phase = Phase::Finished;
                        inv.settle(&Err(with_command(reason, &inv.cmd)));
                        return Poll::Ready(());
                    }
                    match self.spawn(inv, slot) {
                        Ok(running) => self.phase = Phase::Running(running),
                        Err(e) => {
                            self.phase = Phase::Finished;
                            inv.settle(&Err(e));
                            return Poll::Ready(());
                        }
                    }
                }
                Phase::Running(running) => {
                    let mode = self.mode;
                    if Self::poll_running(running, inv, mode, cx).is_pending() {
                        return Poll::Pending;
                    }
                    let Phase::Running(running) =
                        std::mem::replace(&mut self.phase, Phase::Finished)
                    else {
                        return Poll::Ready(());
                    };
                    self.finish(inv, *running);
                    return Poll::Ready(());
                }
            }
        }
    }

    fn spawn(&mut self, inv: &Arc<Invocation>, slot: Release) -> Result<Box<Running>> {
        let exec = &inv.exec;
        let cmd = &inv.cmd;
        let spec = ProcessSpec {
            executable: cmd.executable.clone(),
            args: cmd.args.clone(),
            cwd: cmd.cwd.clone(),
            env: cmd.env.clone(),
            stdin: if cmd.interactive_stdin {
                ProcessStdin::Pipe
            } else {
                cmd.stdin
                    .clone()
                    .map_or(ProcessStdin::Ignore, ProcessStdin::Bytes)
            },
            windows_hide: Some(true),
        };
        let tags = [("subcommand", cmd.subcommand.as_str())];
        let child = match exec.spawner.spawn(&spec, &CallOptions::default()) {
            Ok(child) => child,
            Err(e) => {
                drop(slot);
                exec.metrics.counter("git.spawn.failed", &tags).inc();
                return Err(spawn_error(e, cmd));
            }
        };
        exec.metrics.counter("git.spawn", &tags).inc();
        self.slot = Some(slot);
        let control = Arc::clone(&child.control);
        let (close_stdin, abandoned) = {
            let mut state = lock(&inv.state);
            state.started = Started::Spawned(Arc::clone(&control));
            (state.close_stdin_requested, state.abandon_on_spawn.take())
        };
        let mut stdout = Some(child.stdout);
        if self.mode == StdoutMode::Stream {
            *lock(&inv.stdout_pipe) = stdout.take();
        }
        if close_stdin {
            control.close_stdin();
        }
        let weak: Weak<Invocation> = Arc::downgrade(inv);
        if let Some(timeout) = cmd.timeout {
            let exec_deadline = CancellationToken::with_timeout(exec.clock.as_ref(), timeout);
            let target = weak.clone();
            let registration = exec_deadline.on_cancel(move |_| {
                if let Some(inv) = target.upgrade() {
                    inv.interrupt(Interruption::Timeout(timeout), KillMode::Tree);
                }
            });
            self.guards.push(Box::new(registration));
            self.guards.push(Box::new(exec_deadline));
        }
        let target = weak;
        let registration = self.linked.on_cancel(move |reason| {
            if let Some(inv) = target.upgrade() {
                inv.on_cancel(reason);
            }
        });
        self.guards.push(Box::new(registration));
        if let Some(reason) = abandoned {
            inv.interrupt(
                Interruption::Cancel {
                    error: reason,
                    kill: true,
                },
                KillMode::Tree,
            );
        }
        Ok(Box::new(Running {
            control,
            exit_future: Some(child.exit),
            exit: None,
            stderr: Some(child.stderr),
            decoder: Utf8Stream::default(),
            tail: TextTail::new(STDERR_KEEP_BYTES),
            stdout,
            chunks: Vec::new(),
            size: 0,
            started_at: exec.clock.monotonic(),
            grace: None,
        }))
    }

    /// Reads the pipes and waits for the exit (and the pipes, within the grace period).
    fn poll_running(
        r: &mut Running,
        inv: &Arc<Invocation>,
        mode: StdoutMode,
        cx: &mut Context<'_>,
    ) -> Poll<()> {
        if let Some(stderr) = r.stderr.as_mut() {
            let mut texts: Vec<String> = Vec::new();
            let mut ended = false;
            loop {
                match stderr.as_mut().poll_next(cx) {
                    Poll::Ready(Some(chunk)) => texts.push(r.decoder.decode(&chunk)),
                    Poll::Ready(None) => {
                        texts.push(r.decoder.finish());
                        ended = true;
                        break;
                    }
                    Poll::Pending => break,
                }
            }
            if ended {
                r.stderr = None;
            }
            if !texts.is_empty() || ended {
                let mut state = lock(&inv.state);
                for text in texts {
                    r.tail.append(&text);
                    // Only a stream has a stderr consumer.
                    if mode == StdoutMode::Stream {
                        state.stderr_queue.push(text);
                    }
                }
                if ended {
                    state.stderr_queue.end();
                }
                drop(state);
                inv.wakers.wake_all();
            }
        }
        if let (Some(stdout), StdoutMode::Buffer { limit }) = (r.stdout.as_mut(), mode) {
            loop {
                match stdout.as_mut().poll_next(cx) {
                    Poll::Ready(Some(chunk)) => {
                        let overflowed = matches!(
                            lock(&inv.state).interruption,
                            Some(Interruption::Overflow(_))
                        );
                        if overflowed {
                            continue;
                        }
                        if r.size + chunk.len() > limit {
                            inv.interrupt(Interruption::Overflow(limit), KillMode::Tree);
                            continue;
                        }
                        r.size += chunk.len();
                        r.chunks.push(chunk);
                    }
                    Poll::Ready(None) => {
                        r.stdout = None;
                        break;
                    }
                    Poll::Pending => break,
                }
            }
        }
        if mode == StdoutMode::Stream && lock(&inv.state).consumer_gone {
            // Nobody reads stdout: drain it so that git never blocks on a full pipe.
            let mut pipe = lock(&inv.stdout_pipe);
            while let Some(stream) = pipe.as_mut() {
                match stream.as_mut().poll_next(cx) {
                    Poll::Ready(Some(_)) => {}
                    Poll::Ready(None) => *pipe = None,
                    Poll::Pending => break,
                }
            }
        }
        if r.exit.is_none()
            && let Some(future) = r.exit_future.as_mut()
            && let Poll::Ready(exit) = future.as_mut().poll(cx)
        {
            r.exit = Some(exit);
            r.exit_future = None;
        }
        if r.exit.is_none() {
            return Poll::Pending;
        }
        if r.stderr.is_some() || r.stdout.is_some() {
            let expired = if let Some((_, expired)) = &r.grace {
                expired.load(Ordering::SeqCst)
            } else {
                {
                    let expired = Arc::new(AtomicBool::new(false));
                    let flag = Arc::clone(&expired);
                    let wakers = Arc::clone(&inv.wakers);
                    let timer = inv.exec.clock.set_timeout(
                        inv.exec.grace,
                        Box::new(move || {
                            flag.store(true, Ordering::SeqCst);
                            wakers.wake_all();
                        }),
                    );
                    r.grace = Some((timer, expired));
                    false
                }
            };
            if !expired {
                return Poll::Pending;
            }
        }
        Poll::Ready(())
    }

    /// Maps the outcome of an exited process and settles the invocation.
    fn finish(&mut self, inv: &Arc<Invocation>, mut r: Running) {
        let exec = &inv.exec;
        let cmd = &inv.cmd;
        // Registrations first, then the slot (which may hand it to the next request).
        self.guards.clear();
        self.deadline = None;
        drop(self.slot.take());
        drop(r.grace.take());
        let exit = r.exit.take().unwrap_or_default();
        let duration = exec.clock.monotonic().saturating_sub(r.started_at);
        let stderr = r.tail.text().to_owned();
        let interruption = lock(&inv.state).interruption.clone();
        let expected = |code: Option<i32>| code.is_some_and(|c| cmd.expected_exit.contains(&c));
        let result = match interruption {
            Some(Interruption::Timeout(timeout)) => {
                let ms = duration_ms(timeout);
                Err(AppError::new(
                    ErrorCode::Timeout,
                    Message::new(
                        "error.git.timeout",
                        "git {subcommand} timed out after {ms} ms.",
                    )
                    .with_param("subcommand", cmd.subcommand.as_str())
                    .with_param("ms", ms),
                )
                .with_detail("timeoutMs", ms)
                .with_command(&cmd.redacted_argv)
                .with_stderr_tail(&stderr))
            }
            Some(Interruption::Overflow(limit)) => Err(AppError::new(
                ErrorCode::Io,
                Message::new(
                    "error.git.outputTooLarge",
                    "git {subcommand} produced more than {limit} bytes of output.",
                )
                .with_param("subcommand", cmd.subcommand.as_str())
                .with_param("limit", limit),
            )
            .with_detail("reason", "outputTooLarge")
            .with_command(&cmd.redacted_argv)),
            Some(Interruption::Cancel { error, kill }) if kill || !expected(exit.code) => {
                Err(with_command(error, cmd))
            }
            _ if expected(exit.code) => Ok(GitOutputMeta {
                exit_code: exit.code.unwrap_or_default(),
                duration,
                stderr,
            }),
            _ => {
                let stdout_tail = decode_tail(&r.chunks);
                let e = exec.classifier.classify(
                    cmd,
                    exit.code,
                    exit.signal.as_deref(),
                    &stderr,
                    &stdout_tail,
                );
                tracing::debug!(
                    command = ?cmd.redacted_argv,
                    code = e.code().as_str(),
                    exit_code = exit.code,
                    signal = exit.signal.as_deref(),
                    duration_ms = duration_ms(duration),
                    "git.failed"
                );
                Err(e)
            }
        };
        if let Err(e) = &result {
            exec.metrics
                .counter("git.failed", &[("code", e.code().as_str())])
                .inc();
        }
        if let StdoutMode::Buffer { .. } = self.mode {
            let stdout = concat_bytes(&r.chunks, Some(r.size));
            lock(&inv.state).stdout_buffer = Some(stdout);
        }
        drop(r);
        inv.settle(&result);
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // Every handle is gone while the process runs (see the module docs).
        if let Phase::Running(r) = &self.phase
            && r.exit.is_none()
        {
            match self.cancellable {
                CancelMode::Kill => r.control.kill(KillMode::Tree),
                CancelMode::Cooperative => r.control.kill(KillMode::Graceful),
                CancelMode::QueuedOnly => {}
            }
        }
    }
}
