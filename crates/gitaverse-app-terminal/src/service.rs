//! `TerminalService`: registry of terminal sessions per worktree over a `PtyPort`. Port of
//! `terminal/service.ts`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gitaverse_app_session::{RegistryEvent, RepositoryRegistry, SessionCore};
use gitaverse_domain::{RepoId, RepoPath};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, Deferred, ErrorCode, EventBus, Release, Resolver, Result,
    TimerSource, deferred,
};
use gitaverse_ports::{PtyExit, PtyHandle, PtyPort, PtySignal, PtySpawnOptions, ShellSpec};

use crate::buffer::OutputBuffer;
use crate::cwd::CwdTracker;
use crate::support::{terminal_error, utf16_len};
use crate::types::{
    OpenTerminalOptions, TerminalAttachment, TerminalCloseReason, TerminalEvent, TerminalFilter,
    TerminalId, TerminalInfo, TerminalState,
};

/// Defaults of [`TerminalServiceDeps`]'s tunables (TS `terminalDefaults`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalDefaults {
    /// Replay buffer per terminal, in UTF-16 code units.
    pub buffer_chars: usize,
    /// Largest single `write`, in UTF-16 code units.
    pub max_write_chars: usize,
    /// Terminals per worktree of one repository.
    pub max_per_worktree: usize,
    /// Terminals in the whole service.
    pub max_total: usize,
    /// How long `close` waits for the process after `SIGHUP` before `SIGKILL`.
    pub close_grace: Duration,
}

/// The default tunables (TS `terminalDefaults`): 1 Mi units of replay and of input per write,
/// 8 terminals per worktree, 64 in total, a 2 s close grace period.
pub const TERMINAL_DEFAULTS: TerminalDefaults = TerminalDefaults {
    buffer_chars: 1024 * 1024,
    max_write_chars: 1024 * 1024,
    max_per_worktree: 8,
    max_total: 64,
    close_grace: Duration::from_millis(2000),
};

/// Lists the worktrees of a session's repository (TS `listWorktrees`). The returned future owns
/// what it needs (clone the session's engine handles and the options).
pub type ListWorktrees = Arc<
    dyn Fn(&SessionCore, &CallOptions) -> BoxFuture<'static, Result<Vec<RepoPath>>> + Send + Sync,
>;

/// Issues terminal ids (TS `newId`).
pub type NewTerminalId = Arc<dyn Fn() -> String + Send + Sync>;

/// Dependencies of [`TerminalService`] (TS `TerminalServiceDeps`; the logger is `tracing`).
#[derive(Clone)]
pub struct TerminalServiceDeps {
    /// Starts the pseudo-terminals.
    pub pty: Arc<dyn PtyPort>,
    /// The shell every terminal runs (chosen by the host, e.g. from the environment).
    pub shell: ShellSpec,
    /// Timers for the close grace period.
    pub clock: Arc<dyn TimerSource>,
    /// Lists the worktrees of a session's repository, so `open` may target a linked worktree.
    /// Without it only the session's own worktree is accepted.
    pub list_worktrees: Option<ListWorktrees>,
    /// Default [`TERMINAL_DEFAULTS`]`.buffer_chars`.
    pub buffer_chars: Option<usize>,
    /// Default [`TERMINAL_DEFAULTS`]`.max_write_chars`.
    pub max_write_chars: Option<usize>,
    /// Default [`TERMINAL_DEFAULTS`]`.max_per_worktree`.
    pub max_per_worktree: Option<usize>,
    /// Default [`TERMINAL_DEFAULTS`]`.max_total`.
    pub max_total: Option<usize>,
    /// Default [`TERMINAL_DEFAULTS`]`.close_grace`.
    pub close_grace: Option<Duration>,
    /// Id source (default: `term-1`, `term-2`, ...).
    pub new_id: Option<NewTerminalId>,
}

impl TerminalServiceDeps {
    /// The required dependencies, every tunable at its default and no worktree lister.
    pub fn new(pty: Arc<dyn PtyPort>, shell: ShellSpec, clock: Arc<dyn TimerSource>) -> Self {
        Self {
            pty,
            shell,
            clock,
            list_worktrees: None,
            buffer_chars: None,
            max_write_chars: None,
            max_per_worktree: None,
            max_total: None,
            close_grace: None,
            new_id: None,
        }
    }
}

impl fmt::Debug for TerminalServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalServiceDeps")
            .field("shell", &self.shell)
            .field("list_worktrees", &self.list_worktrees.is_some())
            .field("buffer_chars", &self.buffer_chars)
            .field("max_write_chars", &self.max_write_chars)
            .field("max_per_worktree", &self.max_per_worktree)
            .field("max_total", &self.max_total)
            .field("close_grace", &self.close_grace)
            .finish_non_exhaustive()
    }
}

type OutputListener = Arc<dyn Fn(&str, u64) + Send + Sync>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The mutable part of a terminal.
struct EntryState {
    buffer: OutputBuffer,
    cwd_tracker: CwdTracker,
    listeners: Vec<(u64, OutputListener)>,
    next_listener: u64,
    /// The pty subscriptions (data, exit).
    releases: Vec<Release>,
    /// The close grace timer.
    timer: Option<Release>,
    cwd: RepoPath,
    cols: u16,
    rows: u16,
    exit: Option<PtyExit>,
    /// Set from the moment shutdown starts (before the kill, which may report the exit
    /// synchronously); the first reason wins (TS `closing` + the reason of the shutdown).
    closing: Option<TerminalCloseReason>,
    /// The terminal was forgotten and `terminal.closed` published.
    finished: bool,
    /// Closers waiting for the shutdown (TS: every closer awaits the same promise).
    waiters: Vec<Resolver<()>>,
}

struct Entry {
    id: TerminalId,
    repo_id: RepoId,
    worktree: RepoPath,
    pid: u32,
    pty: Arc<dyn PtyHandle>,
    state: Mutex<EntryState>,
}

impl Entry {
    fn info(&self) -> TerminalInfo {
        let s = lock(&self.state);
        TerminalInfo {
            id: self.id.clone(),
            repo_id: self.repo_id.clone(),
            worktree: self.worktree.clone(),
            cwd: s.cwd.clone(),
            state: if s.exit.is_none() {
                TerminalState::Running
            } else {
                TerminalState::Exited
            },
            exit: s.exit,
            cols: s.cols,
            rows: s.rows,
            pid: self.pid,
            buffered_chars: s.buffer.size(),
        }
    }
}

#[derive(Default)]
struct ServiceState {
    /// In opening order (TS `Map` order).
    entries: Vec<Arc<Entry>>,
    /// Opens between their limit check and their registration: they count against the limits
    /// (TS checked and registered without an `await` in between).
    reservations: Vec<(u64, RepoId, RepoPath)>,
    next_reservation: u64,
    counter: u64,
    disposed: bool,
}

impl ServiceState {
    fn find(&self, id: &TerminalId) -> Option<Arc<Entry>> {
        self.entries.iter().find(|e| &e.id == id).cloned()
    }
}

struct Inner {
    pty: Arc<dyn PtyPort>,
    shell: ShellSpec,
    clock: Arc<dyn TimerSource>,
    list_worktrees: Option<ListWorktrees>,
    new_id: Option<NewTerminalId>,
    buffer_chars: usize,
    max_write: usize,
    max_per_worktree: usize,
    max_total: usize,
    grace: Duration,
    events: EventBus<TerminalEvent>,
    state: Mutex<ServiceState>,
}

/// Normalises a worktree path for comparison (separators and trailing slashes).
fn same_path(a: &str, b: &str) -> bool {
    fn norm(p: &str) -> String {
        let s = p.replace('\\', "/");
        if s.chars().count() > 1 {
            s.trim_end_matches('/').to_owned()
        } else {
            s
        }
    }
    norm(a) == norm(b)
}

/// `^[A-Za-z_][A-Za-z0-9_]*$`
fn is_env_key(k: &str) -> bool {
    let mut chars = k.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn validate_env(env: Option<&BTreeMap<String, String>>) -> Result<()> {
    for (k, v) in env.into_iter().flatten() {
        if !is_env_key(k) || v.contains('\0') {
            return Err(terminal_error(
                ErrorCode::InvalidArgument,
                "terminal.env",
                "Invalid environment variable.",
            )
            .with_detail("name", k.as_str()));
        }
    }
    Ok(())
}

fn disposed_error() -> AppError {
    terminal_error(
        ErrorCode::PreconditionFailed,
        "terminal.disposed",
        "Terminals are shut down.",
    )
}

fn not_found(id: &TerminalId) -> AppError {
    terminal_error(
        ErrorCode::NotFound,
        "terminal.notFound",
        "There is no such terminal.",
    )
    .with_detail("id", id.as_str())
}

fn exited_error() -> AppError {
    terminal_error(
        ErrorCode::PreconditionFailed,
        "terminal.exited",
        "The terminal process has ended.",
    )
}

/// Removes an open's limit reservation however the open ends.
struct Reservation<'a> {
    inner: &'a Inner,
    id: u64,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        lock(&self.inner.state)
            .reservations
            .retain(|(id, _, _)| *id != self.id);
    }
}

/// Owns the terminals of the open repositories (TS `TerminalService`). Output is buffered
/// (bounded) so a view that attaches late can replay it; the shell's reported working directory
/// is tracked; terminals end with their process, [`close`](Self::close),
/// [`close_session`](Self::close_session) (a repository was closed) or
/// [`dispose`](Self::dispose).
///
/// Output is never logged: it may contain secrets typed or printed by the user.
///
/// Shutdown is driven by the pty's exit callback and the grace timer, not by the closer's
/// future: a closer that goes away (its future dropped) does not stop a shutdown, and
/// [`watch_registry`](Self::watch_registry) starts shutdowns from a synchronous listener
/// without spawning. Listener panics are defects and propagate (rust-coding-standards.md
/// §5.6); no internal lock is held while listeners run.
pub struct TerminalService {
    inner: Arc<Inner>,
    /// Lifecycle and output events (Observer).
    pub events: EventBus<TerminalEvent>,
}

impl fmt::Debug for TerminalService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalService")
            .field("terminals", &lock(&self.inner.state).entries.len())
            .finish_non_exhaustive()
    }
}

impl TerminalService {
    /// A service with no terminals.
    pub fn new(deps: TerminalServiceDeps) -> Self {
        let events = EventBus::new();
        let d = TERMINAL_DEFAULTS;
        Self {
            inner: Arc::new(Inner {
                pty: deps.pty,
                shell: deps.shell,
                clock: deps.clock,
                list_worktrees: deps.list_worktrees,
                new_id: deps.new_id,
                buffer_chars: deps.buffer_chars.unwrap_or(d.buffer_chars),
                max_write: deps.max_write_chars.unwrap_or(d.max_write_chars),
                max_per_worktree: deps.max_per_worktree.unwrap_or(d.max_per_worktree),
                max_total: deps.max_total.unwrap_or(d.max_total),
                grace: deps.close_grace.unwrap_or(d.close_grace),
                events: events.clone(),
                state: Mutex::default(),
            }),
            events,
        }
    }

    /// Starts a terminal in a worktree of `session`'s repository.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (bad worktree, size or environment), `PreconditionFailed` (bare
    /// repository, limit reached, service disposed), `Cancelled` (`opts.cancel`, checked before
    /// and after the worktree lookup), `Internal` (the id source repeated an id), and the pty
    /// port's errors (`NotFound`, `Unsupported`, `Io`).
    pub async fn open(
        &self,
        session: &SessionCore,
        options: &OpenTerminalOptions,
        opts: &CallOptions,
    ) -> Result<TerminalId> {
        let inner = &self.inner;
        if lock(&inner.state).disposed {
            return Err(disposed_error());
        }
        opts.cancel.check()?;
        validate_env(options.env.as_ref())?;
        let worktree = inner
            .resolve_worktree(session, options.worktree.as_deref(), opts)
            .await?;
        // State may have changed while awaiting.
        opts.cancel.check()?;
        let reservation = inner.reserve(&session.id, &worktree)?;
        let mut spawn = PtySpawnOptions::new(PathBuf::from(worktree.as_str()));
        if let Some(env) = &options.env {
            spawn.env.clone_from(env);
        }
        if let Some(cols) = options.cols {
            spawn.cols = cols;
        }
        if let Some(rows) = options.rows {
            spawn.rows = rows;
        }
        // The terminal outlives this call: its own options, so cancelling the open later does
        // not kill the shell.
        let pty: Arc<dyn PtyHandle> = Arc::from(inner.pty.spawn(
            &inner.shell,
            &spawn,
            &CallOptions::default(),
        )?);
        let id = TerminalId::new(inner.next_id());
        let entry = Arc::new(Entry {
            id: id.clone(),
            repo_id: session.id.clone(),
            worktree: worktree.clone(),
            pid: pty.pid(),
            state: Mutex::new(EntryState {
                buffer: OutputBuffer::new(inner.buffer_chars),
                cwd_tracker: CwdTracker::new(),
                listeners: Vec::new(),
                next_listener: 0,
                releases: Vec::new(),
                timer: None,
                cwd: worktree,
                cols: pty.cols(),
                rows: pty.rows(),
                exit: None,
                closing: None,
                finished: false,
                waiters: Vec::new(),
            }),
            pty: Arc::clone(&pty),
        });
        let refused = {
            let mut state = lock(&inner.state);
            if state.disposed {
                Some(disposed_error())
            } else if state.find(&id).is_some() {
                // A defective injected id source must not let one terminal shadow (and leak)
                // another.
                Some(
                    terminal_error(
                        ErrorCode::Internal,
                        "terminal.duplicateId",
                        "Terminal id already in use.",
                    )
                    .with_detail("id", id.as_str()),
                )
            } else {
                // The slot becomes the entry in one critical section, so it never counts twice.
                state.reservations.retain(|(r, _, _)| *r != reservation.id);
                state.entries.push(Arc::clone(&entry));
                None
            }
        };
        if let Some(error) = refused {
            pty.kill(PtySignal::Kill);
            return Err(error);
        }
        inner.subscribe(&entry);
        tracing::debug!(id = %id, repo_id = %session.id, pid = entry.pid, "terminal opened");
        inner.emit(&TerminalEvent::Opened { info: entry.info() });
        Ok(id)
    }

    /// Sends keyboard input.
    ///
    /// # Errors
    ///
    /// `NotFound` (unknown or closing), `InvalidArgument` (longer than `max_write_chars`
    /// UTF-16 units), `PreconditionFailed` (the process ended), and the pty's own errors.
    pub fn write(&self, id: &TerminalId, data: &str) -> Result<()> {
        let entry = self.inner.live(id)?;
        if utf16_len(data) > self.inner.max_write {
            return Err(terminal_error(
                ErrorCode::InvalidArgument,
                "terminal.writeTooLarge",
                "The input is too large.",
            )
            .with_detail("max", self.inner.max_write));
        }
        if lock(&entry.state).exit.is_some() {
            return Err(exited_error());
        }
        entry.pty.write(data)
    }

    /// Resizes a terminal and publishes `terminal.resized`.
    ///
    /// # Errors
    ///
    /// `NotFound` (unknown or closing), `InvalidArgument` (a zero size, or one the pty refuses),
    /// `PreconditionFailed` (the process ended).
    pub fn resize(&self, id: &TerminalId, cols: u16, rows: u16) -> Result<()> {
        let entry = self.inner.live(id)?;
        if cols < 1 || rows < 1 {
            return Err(terminal_error(
                ErrorCode::InvalidArgument,
                "terminal.size",
                "The terminal size must be positive integers.",
            ));
        }
        if lock(&entry.state).exit.is_some() {
            return Err(exited_error());
        }
        entry.pty.resize(cols, rows)?;
        {
            let mut s = lock(&entry.state);
            s.cols = cols;
            s.rows = rows;
        }
        self.inner.emit(&TerminalEvent::Resized {
            id: id.clone(),
            cols,
            rows,
        });
        Ok(())
    }

    /// Ends a terminal and forgets it: `SIGHUP`, then `SIGKILL` after the grace period.
    /// Resolves when the process ended (or the grace period ran out after `SIGKILL`). Dropping
    /// the future does not stop the shutdown.
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown (or already closed) terminal.
    pub async fn close(&self, id: &TerminalId) -> Result<()> {
        let entry = lock(&self.inner.state)
            .find(id)
            .ok_or_else(|| not_found(id))?;
        let done = self.inner.shutdown(&entry, TerminalCloseReason::Requested);
        let _ = done.await;
        Ok(())
    }

    /// Closes every terminal of a repository (call when its session closes; TS default reason
    /// `sessionClosed`). Never fails.
    pub async fn close_session(&self, repo_id: &RepoId, reason: TerminalCloseReason) {
        for done in self.inner.close_session(repo_id, reason) {
            let _ = done.await;
        }
    }

    /// Closes a repository's terminals whenever `registry` closes its session (`repo.closed`,
    /// which fires for `RepositoryRegistry::close` and for a direct session `dispose` alike).
    /// Dropping the returned guard stops watching.
    pub fn watch_registry(&self, registry: &RepositoryRegistry) -> Release {
        let weak = Arc::downgrade(&self.inner);
        registry.events.on(move |event| {
            if let RegistryEvent::Closed { id } = event
                && let Some(inner) = weak.upgrade()
            {
                // The shutdowns run on their own (pty exit, grace timer): nothing to await.
                drop(inner.close_session(id, TerminalCloseReason::SessionClosed));
            }
        })
    }

    /// Subscribes to a terminal's output. The replay (buffered earlier output) and the
    /// listener's first chunk follow each other without a gap or an overlap. The listener gets
    /// each chunk with its offset (UTF-16 units produced before it).
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown (or closed) terminal.
    pub fn attach(
        &self,
        id: &TerminalId,
        listener: impl Fn(&str, u64) + Send + Sync + 'static,
    ) -> Result<TerminalAttachment> {
        let entry = lock(&self.inner.state)
            .find(id)
            .ok_or_else(|| not_found(id))?;
        let (replay, truncated, offset, key) = {
            let mut s = lock(&entry.state);
            let replay = s.buffer.snapshot();
            let key = s.next_listener;
            s.next_listener += 1;
            s.listeners.push((key, Arc::new(listener)));
            (replay, s.buffer.truncated(), s.buffer.total(), key)
        };
        let weak = Arc::downgrade(&entry);
        Ok(TerminalAttachment {
            replay,
            truncated,
            offset,
            release: Release::new(move || {
                if let Some(entry) = weak.upgrade() {
                    let removed: Vec<_> = {
                        let mut s = lock(&entry.state);
                        let (removed, kept) = std::mem::take(&mut s.listeners)
                            .into_iter()
                            .partition(|(k, _)| *k == key);
                        s.listeners = kept;
                        removed
                    };
                    drop(removed);
                }
            }),
        })
    }

    /// The terminal with `id`, if it is registered.
    pub fn get(&self, id: &TerminalId) -> Option<TerminalInfo> {
        let entry = lock(&self.inner.state).find(id)?;
        Some(entry.info())
    }

    /// The registered terminals matching `filter`, in opening order.
    pub fn list(&self, filter: &TerminalFilter) -> Vec<TerminalInfo> {
        let entries = lock(&self.inner.state).entries.clone();
        entries
            .iter()
            .filter(|e| filter.repo_id.as_ref().is_none_or(|r| &e.repo_id == r))
            .filter(|e| {
                filter
                    .worktree
                    .as_deref()
                    .is_none_or(|w| same_path(e.worktree.as_str(), w))
            })
            .map(|e| e.info())
            .collect()
    }

    /// Closes every terminal; the service refuses new ones afterwards, and the event listeners
    /// are dropped once the terminals are closed. Idempotent; never fails.
    pub async fn dispose(&self) {
        let entries = {
            let mut state = lock(&self.inner.state);
            state.disposed = true;
            state.entries.clone()
        };
        let waits: Vec<Deferred<()>> = entries
            .iter()
            .map(|e| self.inner.shutdown(e, TerminalCloseReason::ServiceDisposed))
            .collect();
        for done in waits {
            let _ = done.await;
        }
        self.events.clear();
    }
}

impl Inner {
    fn next_id(&self) -> String {
        if let Some(new_id) = &self.new_id {
            return new_id();
        }
        let mut state = lock(&self.state);
        state.counter += 1;
        format!("term-{}", state.counter)
    }

    fn emit(&self, event: &TerminalEvent) {
        self.events.emit(event);
    }

    fn live(&self, id: &TerminalId) -> Result<Arc<Entry>> {
        let entry = lock(&self.state).find(id).ok_or_else(|| not_found(id))?;
        if lock(&entry.state).closing.is_some() {
            return Err(not_found(id));
        }
        Ok(entry)
    }

    async fn resolve_worktree(
        &self,
        session: &SessionCore,
        requested: Option<&str>,
        opts: &CallOptions,
    ) -> Result<RepoPath> {
        let own = session.info.worktree.as_ref();
        let Some(requested) = requested else {
            return own.cloned().ok_or_else(|| {
                terminal_error(
                    ErrorCode::PreconditionFailed,
                    "terminal.bare",
                    "A bare repository has no worktree.",
                )
            });
        };
        let parsed = RepoPath::parse(requested)?;
        if let Some(own) = own
            && same_path(own.as_str(), parsed.as_str())
        {
            return Ok(own.clone());
        }
        if let Some(list) = &self.list_worktrees {
            let known = list(session, opts).await?;
            if let Some(hit) = known
                .into_iter()
                .find(|w| same_path(w.as_str(), parsed.as_str()))
            {
                return Ok(hit);
            }
        }
        Err(terminal_error(
            ErrorCode::InvalidArgument,
            "terminal.unknownWorktree",
            "The path is not a worktree of this repository.",
        )
        .with_path(requested))
    }

    /// Checks the limits and the disposal, and holds a slot until the open registers or fails.
    fn reserve(&self, repo_id: &RepoId, worktree: &RepoPath) -> Result<Reservation<'_>> {
        let mut state = lock(&self.state);
        if state.disposed {
            return Err(disposed_error());
        }
        if state.entries.len() + state.reservations.len() >= self.max_total {
            return Err(terminal_error(
                ErrorCode::PreconditionFailed,
                "terminal.tooMany",
                "Too many terminals are open.",
            )
            .with_detail("max", self.max_total));
        }
        let in_worktree = state
            .entries
            .iter()
            .filter(|e| &e.repo_id == repo_id && same_path(e.worktree.as_str(), worktree.as_str()))
            .count()
            + state
                .reservations
                .iter()
                .filter(|(_, r, w)| r == repo_id && same_path(w.as_str(), worktree.as_str()))
                .count();
        if in_worktree >= self.max_per_worktree {
            return Err(terminal_error(
                ErrorCode::PreconditionFailed,
                "terminal.tooManyInWorktree",
                "Too many terminals in this worktree.",
            )
            .with_detail("max", self.max_per_worktree));
        }
        let id = state.next_reservation;
        state.next_reservation += 1;
        state
            .reservations
            .push((id, repo_id.clone(), worktree.clone()));
        Ok(Reservation { inner: self, id })
    }

    /// Subscribes the service to a registered terminal's output and exit.
    fn subscribe(self: &Arc<Self>, entry: &Arc<Entry>) {
        let (inner, weak) = (Arc::downgrade(self), Arc::downgrade(entry));
        let on_data = entry.pty.on_data(Box::new(move |chunk| {
            if let (Some(inner), Some(entry)) = (inner.upgrade(), weak.upgrade()) {
                inner.on_data(&entry, chunk);
            }
        }));
        let (inner, weak) = (Arc::downgrade(self), Arc::downgrade(entry));
        let on_exit = entry.pty.on_exit(Box::new(move |exit| {
            if let (Some(inner), Some(entry)) = (inner.upgrade(), weak.upgrade()) {
                inner.on_exit(&entry, exit);
            }
        }));
        let late = {
            let mut s = lock(&entry.state);
            if s.finished {
                Some([on_data, on_exit])
            } else {
                s.releases.push(on_data);
                s.releases.push(on_exit);
                None
            }
        };
        // Closed while subscribing: nothing to deliver any more.
        drop(late);
    }

    fn on_data(&self, entry: &Entry, chunk: &str) {
        let (offset, listeners, cwd) = {
            let mut s = lock(&entry.state);
            if s.closing.is_some() || s.finished {
                return;
            }
            let offset = s.buffer.total();
            s.buffer.append(chunk);
            let listeners: Vec<OutputListener> =
                s.listeners.iter().map(|(_, l)| Arc::clone(l)).collect();
            let cwd = s.cwd_tracker.feed(chunk).filter(|c| c != &s.cwd);
            if let Some(cwd) = &cwd {
                s.cwd = cwd.clone();
            }
            (offset, listeners, cwd)
        };
        for listener in listeners {
            listener(chunk, offset);
        }
        self.emit(&TerminalEvent::Data {
            id: entry.id.clone(),
            data: chunk.to_owned(),
            offset,
        });
        if let Some(cwd) = cwd {
            self.emit(&TerminalEvent::Cwd {
                id: entry.id.clone(),
                cwd,
            });
        }
    }

    fn on_exit(&self, entry: &Arc<Entry>, exit: PtyExit) {
        let closing = {
            let mut s = lock(&entry.state);
            if s.exit.is_some() || s.finished {
                return;
            }
            s.exit = Some(exit);
            s.closing.is_some()
        };
        if closing {
            self.finish(entry);
        } else {
            self.emit(&TerminalEvent::Exited {
                id: entry.id.clone(),
                exit,
            });
        }
    }

    fn close_session(
        self: &Arc<Self>,
        repo_id: &RepoId,
        reason: TerminalCloseReason,
    ) -> Vec<Deferred<()>> {
        let entries: Vec<Arc<Entry>> = lock(&self.state)
            .entries
            .iter()
            .filter(|e| &e.repo_id == repo_id)
            .cloned()
            .collect();
        entries.iter().map(|e| self.shutdown(e, reason)).collect()
    }

    /// Starts (or joins) the shutdown of `entry`; the returned future settles when the terminal
    /// is forgotten. The first shutdown's reason wins.
    fn shutdown(self: &Arc<Self>, entry: &Arc<Entry>, reason: TerminalCloseReason) -> Deferred<()> {
        let (resolver, done) = deferred::<()>();
        let exited = {
            let mut s = lock(&entry.state);
            if s.finished {
                drop(s);
                resolver.resolve(());
                return done;
            }
            s.waiters.push(resolver);
            if s.closing.is_some() {
                return done;
            }
            s.closing = Some(reason);
            s.exit.is_some()
        };
        if exited {
            self.finish(entry);
            return done;
        }
        entry.pty.kill(PtySignal::Hup);
        let (inner, weak) = (Arc::downgrade(self), Arc::downgrade(entry));
        let timer = self.clock.set_timeout(
            self.grace,
            Box::new(move || {
                if let (Some(inner), Some(entry)) = (inner.upgrade(), weak.upgrade()) {
                    entry.pty.kill(PtySignal::Kill);
                    // After SIGKILL the exit is imminent; do not hang forever on a broken
                    // backend.
                    inner.finish(&entry);
                }
            }),
        );
        let stale = {
            let mut s = lock(&entry.state);
            if s.finished {
                Some(timer)
            } else {
                s.timer = Some(timer);
                None
            }
        };
        // The process ended during the kill: the timer is not needed.
        drop(stale);
        done
    }

    /// Forgets a closing terminal and publishes `terminal.closed`, once.
    fn finish(&self, entry: &Arc<Entry>) {
        let (releases, timer, waiters, listeners, reason) = {
            let mut s = lock(&entry.state);
            if s.finished {
                return;
            }
            s.finished = true;
            (
                std::mem::take(&mut s.releases),
                s.timer.take(),
                std::mem::take(&mut s.waiters),
                std::mem::take(&mut s.listeners),
                s.closing.unwrap_or(TerminalCloseReason::Requested),
            )
        };
        lock(&self.state).entries.retain(|e| !Arc::ptr_eq(e, entry));
        drop((releases, timer, listeners));
        tracing::debug!(id = %entry.id, reason = reason.as_str(), "terminal closed");
        self.emit(&TerminalEvent::Closed {
            id: entry.id.clone(),
            reason,
        });
        for waiter in waiters {
            waiter.resolve(());
        }
    }
}
