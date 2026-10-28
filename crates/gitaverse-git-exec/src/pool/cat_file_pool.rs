//! [`CatFileBatchPool`]: long-lived `git cat-file --batch-command` processes that amortise
//! spawn cost for object reads (architecture.md §5 "Object pool", §9.7). Port of
//! `pool/cat-file-pool.ts`.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use futures_lite::StreamExt;
use futures_lite::future::{or, poll_fn};
use gitaverse_domain::{Oid, RepositoryInfo};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Message, Priority, Release, Result,
    TimerSource,
};
use serde::Serialize;

use super::byte_reader::{ByteReader, DEFAULT_MAX_LINE};
use crate::command::GitCommandBuilder;
use crate::exec::{GitDone, GitRunner, GitStdin, GitStdout, GitStream, concat_bytes, lock};
use crate::locate::GitInstallation;

const DEFAULT_MAX_BODY_BYTES: u64 = 16 * 1024 * 1024;

/// First delay of the reap timer that observes the exit of stopped processes. It doubles up to
/// [`REAP_MAX`] while a stopped process is still running.
const REAP_FIRST: Duration = Duration::from_millis(5);
/// Longest delay between two reap attempts.
const REAP_MAX: Duration = Duration::from_secs(1);

/// Options of [`CatFileBatchPool`].
#[derive(Clone)]
pub struct CatFileBatchPoolOptions {
    /// Most processes alive at once (≥ 1).
    pub max: usize,
    /// An idle process is stopped after this long (> 0).
    pub idle: Duration,
    /// Objects up to this size are read through the pool; bigger ones by a streaming
    /// `cat-file`.
    pub inline_max_bytes: u64,
    /// The installation that builds the commands.
    pub installation: GitInstallation,
    /// Timer source for idle stops and request deadlines.
    pub clock: Arc<dyn TimerSource>,
    /// Default byte cap of a streamed (big) object read (default 16 MiB).
    pub max_body_bytes: Option<u64>,
}

impl std::fmt::Debug for CatFileBatchPoolOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatFileBatchPoolOptions")
            .field("max", &self.max)
            .field("idle", &self.idle)
            .field("inline_max_bytes", &self.inline_max_bytes)
            .field("max_body_bytes", &self.max_body_bytes)
            .finish_non_exhaustive()
    }
}

/// Header of an object.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct ObjectInfo {
    /// Object id.
    pub oid: Oid,
    /// `blob`, `tree`, `commit` or `tag`.
    #[serde(rename = "type")]
    pub object_type: String,
    /// Size in bytes.
    pub size: u64,
}

/// An object with (possibly truncated) content.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct ObjectContent {
    /// Object id.
    pub oid: Oid,
    /// `blob`, `tree`, `commit` or `tag`.
    #[serde(rename = "type")]
    pub object_type: String,
    /// Size in bytes.
    pub size: u64,
    /// The content (at most the byte cap).
    pub body: Vec<u8>,
    /// True when `body` holds fewer than `size` bytes (the byte cap was reached).
    pub truncated: bool,
}

impl ObjectContent {
    fn from_info(info: ObjectInfo, body: Vec<u8>, truncated: bool) -> Self {
        Self {
            oid: info.oid,
            object_type: info.object_type,
            size: info.size,
            body,
            truncated,
        }
    }
}

/// Options of [`CatFileBatchPool::read`] beyond the [`CallOptions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ObjectReadOptions {
    /// Byte cap for objects above `inline_max_bytes` (default `max_body_bytes`).
    pub max_bytes: Option<u64>,
}

/// Pool counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatFilePoolStats {
    /// Processes in the pool.
    pub processes: usize,
    /// Processes serving a request.
    pub busy: usize,
    /// Requests waiting for a process.
    pub waiting: usize,
    /// Processes started since construction.
    pub spawned: u64,
    /// Processes killed because a request broke the protocol or was cancelled mid-response.
    pub evicted: u64,
}

fn pool_error(code: ErrorCode, key: &'static str, fallback: &'static str) -> AppError {
    AppError::new(code, Message::new(key, fallback))
}

fn disposed_error() -> AppError {
    pool_error(
        ErrorCode::Cancelled,
        "error.catFile.disposed",
        "The object reader was closed.",
    )
}

fn ended_error() -> AppError {
    pool_error(
        ErrorCode::Io,
        "error.catFile.ended",
        "The object reader stopped unexpectedly.",
    )
}

fn unexpected(key: &'static str) -> AppError {
    pool_error(
        ErrorCode::ParseError,
        key,
        "Unexpected object reader output.",
    )
}

/// What a request uses of a process.
#[derive(Clone)]
struct ProcRef {
    id: u64,
    reader: Arc<async_lock::Mutex<ByteReader<GitStdout>>>,
    stdin: Arc<GitStdin>,
    abort: CancellationToken,
}

struct Proc {
    handle: ProcRef,
    done: GitDone,
    busy: bool,
    idle: Option<Release>,
}

/// A stopped process waiting to be reaped.
struct Retiring {
    done: GitDone,
    _handle: ProcRef,
}

impl Proc {
    fn retiring(&self) -> Retiring {
        Retiring {
            done: self.done.clone(),
            _handle: self.handle.clone(),
        }
    }
}

#[derive(Default)]
struct WaitSlot {
    result: Option<Result<ProcRef>>,
    waker: Option<Waker>,
}

struct PoolWaiter {
    id: u64,
    slot: Arc<Mutex<WaitSlot>>,
}

#[derive(Default)]
struct PoolState {
    procs: Vec<Proc>,
    waiters: VecDeque<PoolWaiter>,
    disposed: bool,
    spawned: u64,
    evicted: u64,
    next_id: u64,
    /// Stopped processes whose exit has not been observed yet (they still hold a scheduler
    /// slot until it is). Their handles are kept: dropping a process's stdout would abandon its
    /// stream, which kills it, while an idle stop only closes stdin.
    retiring: Vec<Retiring>,
    background: Option<Waker>,
    /// A reap timer is pending (see [`PoolInner::schedule_reap`]).
    reap_armed: bool,
    /// Identifies the pending reap timer, so a timer that already fired is never stored.
    reap_generation: u64,
    /// The pending reap timer; dropping the pool cancels it.
    reap_timer: Option<Release>,
}

struct PoolInner {
    runner: Arc<dyn GitRunner>,
    repo: RepositoryInfo,
    max: usize,
    idle: Duration,
    inline_max_bytes: u64,
    installation: GitInstallation,
    clock: Arc<dyn TimerSource>,
    max_body_bytes: Option<u64>,
    state: Mutex<PoolState>,
}

/// A capped pool of `git cat-file --batch-command` processes for one repository.
///
/// - A request takes an idle process or spawns a new one (up to `max`), so a slow request
///   never blocks the next one while capacity remains (head-of-line avoidance); beyond `max`
///   requests queue in FIFO order.
/// - Objects larger than `inline_max_bytes` are not read through the pool: a dedicated
///   `git cat-file <type> <oid>` streams them up to a byte cap and reports `truncated`.
/// - Cancelling a request while its response is being read kills and evicts that process (its
///   protocol position is unknown); cancelling while queued just leaves the queue. Dropping a
///   request future mid-response evicts the process too.
/// - Idle processes are stopped after `idle` (EOF on stdin); [`dispose`](Self::dispose) stops
///   every process and waits for them to exit (pack files can then be deleted on Windows, e.g.
///   before `gc`).
/// - No task is spawned. A stopped process holds its scheduler slot until its exit is observed;
///   the pool observes it from a clock timer (5 ms after the stop, then backing off to 1 s
///   while the process still runs), the TypeScript pool's own timer. So an idle pool never
///   starves the executor of slots, even when no request, [`stats`](Self::stats),
///   [`dispose`](Self::dispose) or [`run`](Self::run) future reaps on the way.
///
/// Specs are passed on stdin, never in argv; they must not contain LF, CR or NUL.
#[derive(Clone)]
pub struct CatFileBatchPool {
    inner: Arc<PoolInner>,
}

impl std::fmt::Debug for CatFileBatchPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatFileBatchPool")
            .field("max", &self.inner.max)
            .finish_non_exhaustive()
    }
}

/// The header line of `cat-file`: `^([0-9a-f]{40}|[0-9a-f]{64}) (\S+) (\d+)$`.
fn parse_header(text: &str) -> Option<(&str, &str, &str)> {
    let mut parts = text.splitn(3, ' ');
    let (oid, kind, size) = (parts.next()?, parts.next()?, parts.next()?);
    let hex = oid.len() == 40 || oid.len() == 64;
    let hex = hex
        && oid
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let kind_ok = !kind.is_empty() && !kind.chars().any(char::is_whitespace);
    let size_ok = !size.is_empty() && size.bytes().all(|b| b.is_ascii_digit());
    (hex && kind_ok && size_ok).then_some((oid, kind, size))
}

async fn read_header(reader: &mut ByteReader<GitStdout>, spec: &str) -> Result<ObjectInfo> {
    let Some(line) = reader.read_line(DEFAULT_MAX_LINE).await else {
        return Err(ended_error());
    };
    let text = String::from_utf8_lossy(&line);
    if let Some((oid, kind, size)) = parse_header(&text) {
        let oid = Oid::parse(oid)?;
        let size = size
            .parse::<u64>()
            .map_err(|_| unexpected("error.catFile.header"))?;
        return Ok(ObjectInfo {
            oid,
            object_type: kind.to_owned(),
            size,
        });
    }
    if text == format!("{spec} missing") {
        return Err(AppError::new(
            ErrorCode::NotFound,
            Message::new("error.catFile.missing", "The object {spec} does not exist.")
                .with_param("spec", spec),
        ));
    }
    // Newer git (2.56) answers a path that names a submodule (a gitlink whose commit is not in
    // this repository) with `<commit id> submodule`; older git says `<spec> missing`.
    if let Some(oid) = text.strip_suffix(" submodule")
        && Oid::parse(oid).is_ok()
    {
        return Err(AppError::new(
            ErrorCode::NotFound,
            Message::new(
                "error.catFile.submodule",
                "The object {spec} is a submodule commit that is not in this repository.",
            )
            .with_param("spec", spec),
        ));
    }
    if text == format!("{spec} ambiguous") {
        return Err(AppError::new(
            ErrorCode::UnknownRevision,
            Message::new(
                "error.catFile.ambiguous",
                "The object name {spec} is ambiguous.",
            )
            .with_param("spec", spec),
        ));
    }
    Err(unexpected("error.catFile.header"))
}

async fn info_of(p: &ProcRef, spec: &str) -> Result<ObjectInfo> {
    p.stdin.write(format!("info {spec}\n").as_bytes()).await;
    let mut reader = p.reader.lock().await;
    read_header(&mut reader, spec).await
}

async fn contents_of(p: &ProcRef, header: ObjectInfo) -> Result<ObjectContent> {
    p.stdin
        .write(format!("contents {}\n", header.oid).as_bytes())
        .await;
    let mut reader = p.reader.lock().await;
    let again = read_header(&mut reader, header.oid.as_str()).await?;
    if again.oid != header.oid || again.size != header.size {
        return Err(unexpected("error.catFile.mismatch"));
    }
    let size = usize::try_from(header.size).map_err(|_| unexpected("error.catFile.mismatch"))?;
    let (Some(body), Some(lf)) = (reader.read_exact(size).await, reader.read_exact(1).await) else {
        return Err(ended_error());
    };
    if lf != b"\n" {
        return Err(unexpected("error.catFile.terminator"));
    }
    Ok(ObjectContent::from_info(header, body, false))
}

/// Either an inline object or the header of one to stream.
enum Inline {
    Content(ObjectContent),
    Big(ObjectInfo),
}

impl CatFileBatchPool {
    /// A pool for `repo` whose processes run through `runner`.
    ///
    /// # Errors
    ///
    /// `Internal` for invalid options (`max` 0 or a zero `idle`).
    pub fn new(
        runner: Arc<dyn GitRunner>,
        repo: &RepositoryInfo,
        opts: CatFileBatchPoolOptions,
    ) -> Result<Self> {
        if opts.max < 1 {
            return Err(AppError::internal("CatFileBatchPool: max must be ≥ 1"));
        }
        if opts.idle.is_zero() {
            return Err(AppError::internal(
                "CatFileBatchPool: idleMs must be positive",
            ));
        }
        Ok(Self {
            inner: Arc::new(PoolInner {
                runner,
                repo: repo.clone(),
                max: opts.max,
                idle: opts.idle,
                inline_max_bytes: opts.inline_max_bytes,
                installation: opts.installation,
                clock: opts.clock,
                max_body_bytes: opts.max_body_bytes,
                state: Mutex::new(PoolState::default()),
            }),
        })
    }

    /// Current counters (stopped processes that exited are reaped first).
    pub fn stats(&self) -> CatFilePoolStats {
        self.inner.reap();
        let state = lock(&self.inner.state);
        CatFilePoolStats {
            processes: state.procs.len(),
            busy: state.procs.iter().filter(|p| p.busy).count(),
            waiting: state.waiters.len(),
            spawned: state.spawned,
            evicted: state.evicted,
        }
    }

    /// Object id, type and size of `spec` (`HEAD:path`, an oid, `v1^{tree}`...).
    ///
    /// # Errors
    ///
    /// `NotFound` (missing object), `UnknownRevision` (ambiguous), `InvalidArgument` (bad
    /// spec), `Cancelled`, `Timeout`, `Io` (the process died) or `ParseError`.
    pub async fn info(&self, spec: &str, opts: &CallOptions) -> Result<ObjectInfo> {
        self.inner
            .with_proc(spec, opts, |p| async move { info_of(&p, spec).await })
            .await
    }

    /// Header and content of `spec`. Objects above `inline_max_bytes` are streamed by a
    /// separate process and capped at `read.max_bytes` (`truncated` is then true).
    ///
    /// # Errors
    ///
    /// The same errors as [`info`](Self::info).
    pub async fn read(
        &self,
        spec: &str,
        read: ObjectReadOptions,
        opts: &CallOptions,
    ) -> Result<ObjectContent> {
        let inline_max = self.inner.inline_max_bytes;
        let inline = self
            .inner
            .with_proc(spec, opts, |p| async move {
                let header = info_of(&p, spec).await?;
                if header.size > inline_max {
                    return Ok(Inline::Big(header));
                }
                contents_of(&p, header).await.map(Inline::Content)
            })
            .await?;
        match inline {
            Inline::Content(content) => Ok(content),
            Inline::Big(header) => self.inner.stream_big(header, read, opts).await,
        }
    }

    /// Stops every process (waiting for exit) and fails queued and later requests. Idempotent.
    pub async fn dispose(&self) {
        let (waiters, stopped) = {
            let mut state = lock(&self.inner.state);
            let waiters: Vec<PoolWaiter> = if state.disposed {
                Vec::new()
            } else {
                state.disposed = true;
                state.waiters.drain(..).collect()
            };
            let procs: Vec<Proc> = std::mem::take(&mut state.procs);
            let mut stopped = Vec::new();
            for p in procs {
                state.retiring.push(p.retiring());
                stopped.push(p);
            }
            (waiters, stopped)
        };
        for w in waiters {
            resolve(&w.slot, Err(disposed_error()));
        }
        for p in stopped {
            let kill = p.busy;
            finish_stop(p, kill);
        }
        let retiring = std::mem::take(&mut lock(&self.inner.state).retiring);
        for r in retiring {
            let _ = r.done.clone().await;
        }
    }

    /// Reaps stopped processes as soon as they exit (releasing their scheduler slots) until
    /// `cancel` is cancelled or the pool is disposed. Optional: without it, the pool's reap
    /// timer releases the slots a few milliseconds later, and requests, [`stats`](Self::stats)
    /// and [`dispose`](Self::dispose) reap on the way.
    pub fn run(&self, cancel: &CancellationToken) -> impl Future<Output = ()> + Send + 'static {
        let inner = Arc::clone(&self.inner);
        let cancelled = cancel.cancelled();
        let reap = poll_fn(move |cx| {
            let mut retiring = {
                let mut state = lock(&inner.state);
                state.background = Some(cx.waker().clone());
                std::mem::take(&mut state.retiring)
            };
            retiring.retain_mut(|r| Pin::new(&mut r.done).poll(cx).is_pending());
            let mut state = lock(&inner.state);
            state.retiring.extend(retiring);
            if state.disposed && state.retiring.is_empty() {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        });
        async move {
            or(reap, async move {
                cancelled.await;
            })
            .await;
        }
    }
}

/// Settles a waiter slot.
fn resolve(slot: &Mutex<WaitSlot>, result: Result<ProcRef>) {
    let waker = {
        let mut slot = lock(slot);
        if slot.result.is_some() {
            return;
        }
        slot.result = Some(result);
        slot.waker.take()
    };
    if let Some(waker) = waker {
        waker.wake();
    }
}

/// Ends a process removed from the pool: an abort when mid-request (kills a running process;
/// one still queued in the scheduler is dropped without spawning), EOF on stdin when idle (git
/// exits cleanly).
fn finish_stop(p: Proc, kill: bool) {
    drop(p.idle);
    if kill {
        p.handle.abort.cancel();
    } else {
        p.handle.stdin.close();
    }
}

impl PoolInner {
    fn wake_background(state: &mut PoolState) -> Option<Waker> {
        state.background.take()
    }

    /// Advances stopped and idle processes once; forgets the ones that exited.
    fn reap(&self) {
        let (retiring, idle): (Vec<GitDone>, Vec<(u64, GitDone)>) = {
            let state = lock(&self.state);
            (
                state.retiring.iter().map(|r| r.done.clone()).collect(),
                state
                    .procs
                    .iter()
                    .filter(|p| !p.busy)
                    .map(|p| (p.handle.id, p.done.clone()))
                    .collect(),
            )
        };
        for done in &retiring {
            done.poke();
        }
        let dead_idle: Vec<u64> = idle
            .into_iter()
            .filter(|(_, done)| done.poke())
            .map(|(id, _)| id)
            .collect();
        let mut state = lock(&self.state);
        let settled: Vec<Retiring> = state
            .retiring
            .extract_if(.., |r| r.done.is_settled())
            .collect();
        let removed: Vec<Proc> = dead_idle
            .iter()
            .filter_map(|id| {
                let at = state
                    .procs
                    .iter()
                    .position(|p| p.handle.id == *id && !p.busy)?;
                Some(state.procs.remove(at))
            })
            .collect();
        drop(state);
        drop(settled);
        for p in removed {
            drop(p.idle);
        }
    }

    fn spawn_locked(&self, state: &mut PoolState) -> ProcRef {
        let cmd = GitCommandBuilder::new(Some(&self.repo), &self.installation)
            .sub("cat-file")
            .flag("--batch-command")
            .read_only()
            .interactive_stdin()
            .no_timeout()
            .build();
        let abort = CancellationToken::new();
        // Pool processes are long-lived and must not hold reserved interactive slots. The token
        // lets an eviction or `dispose()` drop a process still waiting for a scheduler slot.
        let opts = CallOptions {
            cancel: abort.clone(),
            priority: Some(Priority::Visible),
            ..CallOptions::default()
        };
        let GitStream {
            stdout,
            stderr,
            stdin,
            done,
        } = self.runner.stream(&cmd, &opts);
        drop(stderr);
        let id = state.next_id;
        state.next_id += 1;
        let handle = ProcRef {
            id,
            reader: Arc::new(async_lock::Mutex::new(ByteReader::new(stdout))),
            stdin: Arc::new(stdin),
            abort,
        };
        state.procs.push(Proc {
            handle: handle.clone(),
            done,
            busy: true,
            idle: None,
        });
        state.spawned += 1;
        handle
    }

    /// An idle process, a new one, or a place in the queue.
    async fn acquire(self: &Arc<Self>, signal: &CancellationToken) -> Result<ProcRef> {
        if let Some(reason) = signal.reason() {
            return Err(reason);
        }
        self.reap();
        let (slot, id) = {
            let mut state = lock(&self.state);
            if let Some(p) = state.procs.iter_mut().find(|p| !p.busy) {
                p.busy = true;
                let idle = p.idle.take();
                let handle = p.handle.clone();
                drop(state);
                drop(idle);
                return Ok(handle);
            }
            if state.procs.len() < self.max {
                return Ok(self.spawn_locked(&mut state));
            }
            let slot: Arc<Mutex<WaitSlot>> = Arc::default();
            let id = state.next_id;
            state.next_id += 1;
            state.waiters.push_back(PoolWaiter {
                id,
                slot: Arc::clone(&slot),
            });
            (slot, id)
        };
        let weak = Arc::downgrade(self);
        let target = Arc::clone(&slot);
        let registration = signal.on_cancel(move |reason| {
            if let Some(inner) = weak.upgrade() {
                lock(&inner.state).waiters.retain(|w| w.id != id);
            }
            resolve(&target, Err(reason.clone()));
        });
        WaitFuture {
            inner: Arc::downgrade(self),
            id,
            slot,
            registration: Some(registration),
            done: false,
        }
        .await
    }

    /// Runs `body` on a process, evicting it when the request is cancelled or the protocol
    /// broke, releasing it otherwise.
    async fn with_proc<T, F, Fut>(
        self: &Arc<Self>,
        spec: &str,
        opts: &CallOptions,
        body: F,
    ) -> Result<T>
    where
        F: FnOnce(ProcRef) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        if spec.is_empty() || spec.contains(['\r', '\n', '\0']) {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new("error.catFile.spec", "Invalid object name."),
            ));
        }
        if lock(&self.state).disposed {
            return Err(disposed_error());
        }
        let deadline = opts
            .timeout
            .map(|t| CancellationToken::with_timeout(self.clock.as_ref(), t));
        let mut sources: Vec<&CancellationToken> = vec![&opts.cancel];
        if let Some(d) = &deadline {
            sources.push(d.token());
        }
        let linked = CancellationToken::linked(&sources);
        let p = self.acquire(&linked).await?;
        let mut lease = Lease {
            inner: Arc::clone(self),
            proc: Some(p.clone()),
        };
        let weak = Arc::downgrade(self);
        let target = p.clone();
        let watch = linked.on_cancel(move |_| {
            if let Some(inner) = weak.upgrade() {
                inner.evict(&target);
            }
        });
        let cancelled = linked.cancelled();
        let r = or(body(p), async move { Err(cancelled.await) }).await;
        drop(watch);
        let Some(p) = lease.proc.take() else {
            return r;
        };
        if let Some(reason) = linked.reason() {
            self.evict(&p);
            return Err(reason);
        }
        match &r {
            Err(e) if matches!(e.code(), ErrorCode::Io | ErrorCode::ParseError) => {
                self.evict(&p);
                // The protocol broke because dispose() ended the process, not because git
                // misbehaved.
                if lock(&self.state).disposed {
                    return Err(disposed_error());
                }
            }
            _ => self.release(&p),
        }
        r
    }

    /// Returns a process after a successful request: to the next waiter, or idle.
    fn release(self: &Arc<Self>, p: &ProcRef) {
        let mut state = lock(&self.state);
        let Some(at) = state.procs.iter().position(|q| q.handle.id == p.id) else {
            return;
        };
        if let Some(w) = state.waiters.pop_front() {
            drop(state);
            resolve(&w.slot, Ok(p.clone()));
            return;
        }
        let weak = Arc::downgrade(self);
        let id = p.id;
        let timer = self.clock.set_timeout(
            self.idle,
            Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.idle_stop(id);
                }
            }),
        );
        if let Some(proc) = state.procs.get_mut(at) {
            proc.busy = false;
            proc.idle = Some(timer);
        }
    }

    /// The idle timer of process `id` fired.
    fn idle_stop(self: &Arc<Self>, id: u64) {
        let stopped = {
            let mut state = lock(&self.state);
            let Some(at) = state
                .procs
                .iter()
                .position(|p| p.handle.id == id && !p.busy)
            else {
                return;
            };
            let mut p = state.procs.remove(at);
            // This timer is firing; forgetting its handle keeps the release a no-op.
            if let Some(timer) = p.idle.take() {
                timer.detach();
            }
            state.retiring.push(p.retiring());
            let background = Self::wake_background(&mut state);
            (p, background)
        };
        let (p, background) = stopped;
        finish_stop(p, false);
        if let Some(waker) = background {
            waker.wake();
        }
        self.schedule_reap(REAP_FIRST);
    }

    /// Arms the reap timer unless one is pending or nothing is stopped. Each tick reaps the
    /// stopped processes that exited, then re-arms with twice the delay (at most
    /// [`REAP_MAX`]) while some still run. Without it, an idle-stopped process would keep its
    /// scheduler slot until the next request, which could starve executor commands (the
    /// scheduler is the global git concurrency budget).
    fn schedule_reap(self: &Arc<Self>, delay: Duration) {
        let generation = {
            let mut state = lock(&self.state);
            if state.reap_armed || state.retiring.is_empty() {
                return;
            }
            state.reap_armed = true;
            state.reap_generation += 1;
            state.reap_generation
        };
        let weak = Arc::downgrade(self);
        let timer = self.clock.set_timeout(
            delay,
            Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.reap_tick(generation, delay);
                }
            }),
        );
        let mut state = lock(&self.state);
        if state.reap_armed && state.reap_generation == generation {
            state.reap_timer = Some(timer);
        } else {
            // The timer already fired (on another thread): its handle has nothing to cancel.
            drop(state);
            timer.detach();
        }
    }

    /// The reap timer armed with `generation` fired after `delay`.
    fn reap_tick(self: &Arc<Self>, generation: u64, delay: Duration) {
        {
            let mut state = lock(&self.state);
            if !state.reap_armed || state.reap_generation != generation {
                return;
            }
            state.reap_armed = false;
            // This timer is firing; forgetting its handle keeps the release a no-op.
            if let Some(timer) = state.reap_timer.take() {
                timer.detach();
            }
        }
        self.reap();
        self.schedule_reap(delay.saturating_mul(2).min(REAP_MAX));
    }

    /// Kills and forgets a process whose protocol position is unknown.
    fn evict(self: &Arc<Self>, p: &ProcRef) {
        let (removed, handoff, background) = {
            let mut state = lock(&self.state);
            let removed = state
                .procs
                .iter()
                .position(|q| q.handle.id == p.id)
                .map(|at| state.procs.remove(at));
            if let Some(proc) = &removed {
                state.evicted += 1;
                state.retiring.push(proc.retiring());
            }
            // Capacity freed: a waiter may now spawn a fresh process.
            let handoff = if removed.is_some()
                && !state.disposed
                && state.procs.len() < self.max
                && let Some(w) = state.waiters.pop_front()
            {
                Some((w, self.spawn_locked(&mut state)))
            } else {
                None
            };
            (removed, handoff, Self::wake_background(&mut state))
        };
        match removed {
            Some(proc) => finish_stop(proc, true),
            None => p.abort.cancel(),
        }
        if let Some((w, handle)) = handoff {
            resolve(&w.slot, Ok(handle));
        }
        if let Some(waker) = background {
            waker.wake();
        }
        self.schedule_reap(REAP_FIRST);
    }

    async fn stream_big(
        &self,
        header: ObjectInfo,
        read: ObjectReadOptions,
        opts: &CallOptions,
    ) -> Result<ObjectContent> {
        if lock(&self.state).disposed {
            return Err(disposed_error());
        }
        let cap = read
            .max_bytes
            .or(self.max_body_bytes)
            .unwrap_or(DEFAULT_MAX_BODY_BYTES);
        let want = cap.min(header.size);
        let cmd = GitCommandBuilder::new(Some(&self.repo), &self.installation)
            .sub("cat-file")
            .arg(&header.object_type)
            .arg(header.oid.as_str())
            .read_only()
            .build();
        let GitStream {
            mut stdout, done, ..
        } = self.runner.stream(&cmd, opts);
        let mut chunks: Vec<Vec<u8>> = Vec::new();
        let mut got: u64 = 0;
        let capped = want < header.size;
        if want > 0 {
            while let Some(chunk) = stdout.next().await {
                got += u64::try_from(chunk.len()).unwrap_or(u64::MAX);
                chunks.push(chunk);
                // Leaving the loop cancels the stream, which kills the (read-only) process.
                if capped && got >= want {
                    break;
                }
            }
        } else {
            stdout.cancel();
        }
        drop(stdout);
        let outcome = done.await;
        if let Some(reason) = opts.cancel.reason() {
            return Err(reason);
        }
        if let Err(e) = outcome
            && !(capped && got >= want)
        {
            return Err(e);
        }
        if got < want {
            return Err(pool_error(
                ErrorCode::Io,
                "error.catFile.short",
                "The object content ended early.",
            ));
        }
        let body = concat_bytes(&chunks, usize::try_from(want).ok());
        let truncated = u64::try_from(body.len()).unwrap_or(u64::MAX) < header.size;
        Ok(ObjectContent::from_info(header, body, truncated))
    }
}

/// A process held by a request; dropping it before the request finished evicts the process
/// (its protocol position is unknown).
struct Lease {
    inner: Arc<PoolInner>,
    proc: Option<ProcRef>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(p) = self.proc.take() {
            self.inner.evict(&p);
        }
    }
}

/// A queued request.
struct WaitFuture {
    inner: Weak<PoolInner>,
    id: u64,
    slot: Arc<Mutex<WaitSlot>>,
    registration: Option<Release>,
    done: bool,
}

impl Future for WaitFuture {
    type Output = Result<ProcRef>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<ProcRef>> {
        let result = {
            let mut slot = lock(&self.slot);
            let Some(result) = slot.result.take() else {
                slot.waker = Some(cx.waker().clone());
                return Poll::Pending;
            };
            result
        };
        self.done = true;
        drop(self.registration.take());
        Poll::Ready(result)
    }
}

impl Drop for WaitFuture {
    fn drop(&mut self) {
        drop(self.registration.take());
        if self.done {
            return;
        }
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        lock(&inner.state).waiters.retain(|w| w.id != self.id);
        // Handed a process but never took it: give it back.
        let unclaimed = lock(&self.slot).result.take();
        if let Some(Ok(p)) = unclaimed {
            inner.release(&p);
        }
    }
}
