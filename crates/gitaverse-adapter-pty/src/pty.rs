//! `PtyPort` over a pluggable backend (port of `node-pty.ts`).

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Release, Result};
use gitaverse_ports::{
    EnvPort, Platform, PtyDataListener, PtyExit, PtyExitListener, PtyHandle, PtyPort, PtySignal,
    PtySpawnOptions, ShellSpec,
};

use crate::native::NativePtyBackend;
use crate::pty_env::build_pty_env;

/// Largest accepted terminal size in either dimension.
pub const MAX_PTY_SIZE: u16 = 1000;
/// Default width in character cells.
pub const DEFAULT_COLS: u16 = PtySpawnOptions::DEFAULT_COLS;
/// Default height in character cells.
pub const DEFAULT_ROWS: u16 = PtySpawnOptions::DEFAULT_ROWS;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a [`PtyBackend`] starts: the program, its arguments, the initial size, the working
/// directory and the complete environment (nothing is inherited beyond it).
#[derive(Debug, Clone, Copy)]
pub struct PtyBackendSpawn<'a> {
    /// The program, as given (absolute, relative to `cwd`, or a bare name on `PATH`).
    pub file: &'a Path,
    /// Its arguments, verbatim.
    pub args: &'a [String],
    /// Initial width in character cells.
    pub cols: u16,
    /// Initial height in character cells.
    pub rows: u16,
    /// Working directory (an existing directory).
    pub cwd: &'a Path,
    /// The whole environment of the program.
    pub env: &'a BTreeMap<String, String>,
}

/// Starts backend processes: the seam between [`PortablePty`] and `portable-pty` (TS
/// `PtyBackend`, also the seam for unit tests).
pub trait PtyBackend: Send + Sync {
    /// Starts `request` in a new pty. The process reports its output and exit through
    /// `events`, from any thread.
    ///
    /// # Errors
    ///
    /// The OS error of the failed start; `NotFound` (or a "not found" message) for a missing
    /// program.
    fn spawn(
        &self,
        request: &PtyBackendSpawn<'_>,
        events: PtyEvents,
    ) -> io::Result<Box<dyn PtyBackendProcess>>;
}

/// A process started by a [`PtyBackend`] (TS `PtyBackendProcess`).
pub trait PtyBackendProcess: Send + Sync {
    /// OS process id.
    fn pid(&self) -> u32;

    /// Writes keyboard input.
    ///
    /// # Errors
    ///
    /// The I/O error of the write.
    fn write(&self, data: &str) -> io::Result<()>;

    /// Resizes the terminal.
    ///
    /// # Errors
    ///
    /// The I/O error of the resize.
    fn resize(&self, cols: u16, rows: u16) -> io::Result<()>;

    /// Signals the process; `None` terminates it in the backend's default way (POSIX
    /// `SIGHUP`; Windows has no signals and is always called with `None`).
    ///
    /// # Errors
    ///
    /// The I/O error of the kill (the caller ignores it).
    fn kill(&self, signal: Option<PtySignal>) -> io::Result<()>;
}

/// Runs a job later, outside the current call (TS `queueMicrotask`).
pub type Defer = Arc<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>;

type BackendLoader = Arc<dyn Fn() -> io::Result<Arc<dyn PtyBackend>> + Send + Sync>;
type PathCheck = Arc<dyn Fn(&Path) -> bool + Send + Sync>;
type SharedDataListener = Arc<dyn Fn(&str) + Send + Sync>;

struct State {
    next_id: u64,
    data: Vec<(u64, SharedDataListener)>,
    exit: Vec<(u64, PtyExitListener)>,
    exited: Option<PtyExit>,
    /// The cancellation registration of the spawn, released at the exit.
    cancel: Option<Release>,
}

struct Shared {
    state: Mutex<State>,
    /// Closed at the exit; every `exit()` future waits for the close.
    exit_tx: async_channel::Sender<()>,
    exit_rx: async_channel::Receiver<()>,
}

impl Shared {
    fn new() -> Self {
        let (exit_tx, exit_rx) = async_channel::bounded(1);
        Self {
            state: Mutex::new(State {
                next_id: 0,
                data: Vec::new(),
                exit: Vec::new(),
                exited: None,
                cancel: None,
            }),
            exit_tx,
            exit_rx,
        }
    }

    fn exited(&self) -> Option<PtyExit> {
        lock(&self.state).exited
    }
}

/// The sink a backend process reports to: output chunks and the exit. Cheap to clone.
#[derive(Clone)]
pub struct PtyEvents {
    shared: Arc<Shared>,
}

impl fmt::Debug for PtyEvents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PtyEvents")
            .field("exited", &self.shared.exited())
            .finish_non_exhaustive()
    }
}

impl PtyEvents {
    /// Delivers an output chunk to every current data listener, in registration order.
    /// Output after the exit, and empty chunks, reach nobody.
    pub fn data(&self, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        let listeners: Vec<_> = {
            let state = lock(&self.shared.state);
            if state.exited.is_some() {
                return;
            }
            state.data.iter().map(|(_, l)| Arc::clone(l)).collect()
        };
        for listener in listeners {
            listener(chunk);
        }
    }

    /// Reports the exit, once (later calls are ignored): drops the data listeners, notifies
    /// the exit listeners, then resolves every `exit()` future. A `signal` of 0 is not a
    /// signal.
    pub fn exit(&self, exit: PtyExit) {
        let exit = PtyExit {
            exit_code: exit.exit_code,
            signal: exit.signal.filter(|s| *s != 0),
        };
        let (listeners, data, cancel) = {
            let mut state = lock(&self.shared.state);
            if state.exited.is_some() {
                return;
            }
            state.exited = Some(exit);
            (
                std::mem::take(&mut state.exit),
                std::mem::take(&mut state.data),
                state.cancel.take(),
            )
        };
        tracing::debug!(
            exit_code = exit.exit_code,
            signal = exit.signal,
            "pty.exited"
        );
        drop((data, cancel));
        for (_, listener) in listeners {
            listener(exit);
        }
        // As in TS, where awaiting `exit` resumes after the listeners ran.
        self.shared.exit_tx.close();
    }
}

/// Pseudo-terminal sessions backed by `portable-pty` (openpty on Unix, `ConPTY` on Windows),
/// the port of TS `NodePty`.
///
/// Spawn checks everything it can before starting a process: the executable, arguments, size,
/// working directory and environment, and on POSIX that the program exists (forkpty reports a
/// missing program as an exit code, not an error). The shell gets only the allowlisted
/// inherited variables plus the extras ([`build_pty_env`](crate::build_pty_env)).
pub struct PortablePty {
    env: Arc<dyn EnvPort>,
    loader: BackendLoader,
    loaded: Mutex<Option<Arc<dyn PtyBackend>>>,
    is_directory: PathCheck,
    is_executable: PathCheck,
    defer: Defer,
}

impl fmt::Debug for PortablePty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PortablePty")
            .field("platform", &self.env.platform())
            .finish_non_exhaustive()
    }
}

impl PortablePty {
    /// Sessions on the native pty of this host; `env` gives the platform and the inherited
    /// variables.
    pub fn new(env: Arc<dyn EnvPort>) -> Self {
        Self {
            env,
            loader: Arc::new(|| Ok(Arc::new(NativePtyBackend) as Arc<dyn PtyBackend>)),
            loaded: Mutex::new(None),
            is_directory: Arc::new(live_is_directory),
            is_executable: Arc::new(is_executable_file),
            defer: Arc::new(|job| blocking::unblock(job).detach()),
        }
    }

    /// Test seam: replaces the native backend.
    #[must_use]
    pub fn with_backend(self, backend: Arc<dyn PtyBackend>) -> Self {
        self.with_backend_loader(move || Ok(Arc::clone(&backend)))
    }

    /// Test seam: loads the backend lazily on the first spawn; a failed load yields
    /// `Unsupported` and is retried on the next spawn.
    #[must_use]
    pub fn with_backend_loader(
        mut self,
        loader: impl Fn() -> io::Result<Arc<dyn PtyBackend>> + Send + Sync + 'static,
    ) -> Self {
        self.loader = Arc::new(loader);
        *lock(&self.loaded) = None;
        self
    }

    /// Test seam: the directory check of the working directory (default: the file system).
    #[must_use]
    pub fn with_is_directory(mut self, f: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        self.is_directory = Arc::new(f);
        self
    }

    /// Test seam: the executable-file check of the POSIX program lookup (default: a regular
    /// file with an execute permission bit).
    #[must_use]
    pub fn with_is_executable(mut self, f: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        self.is_executable = Arc::new(f);
        self
    }

    /// Test seam: how a listener added after the exit is called later (default: on the
    /// `blocking` pool).
    #[must_use]
    pub fn with_defer(mut self, defer: Defer) -> Self {
        self.defer = defer;
        self
    }

    fn backend(&self) -> Result<Arc<dyn PtyBackend>> {
        let mut loaded = lock(&self.loaded);
        if let Some(backend) = loaded.as_ref() {
            return Ok(Arc::clone(backend));
        }
        match (self.loader)() {
            Ok(backend) => {
                *loaded = Some(Arc::clone(&backend));
                Ok(backend)
            }
            Err(e) => Err(fail(
                ErrorCode::Unsupported,
                "pty.unavailable",
                "Terminals are not available on this system.",
            )
            .with_cause_message(describe(&e))),
        }
    }
}

fn fail(code: ErrorCode, key: &'static str, fallback: &'static str) -> AppError {
    AppError::new(code, Message::new(key, fallback))
}

fn size_invalid() -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "pty.size.invalid",
            "The terminal size must be whole numbers from 1 to {max}.",
        )
        .with_param("max", u32::from(MAX_PTY_SIZE)),
    )
}

fn ended() -> AppError {
    fail(
        ErrorCode::PreconditionFailed,
        "pty.ended",
        "The terminal session has ended.",
    )
}

fn valid_size(n: u16) -> bool {
    (1..=MAX_PTY_SIZE).contains(&n)
}

fn has_nul(p: &Path) -> bool {
    p.as_os_str().as_encoded_bytes().contains(&0)
}

/// The cause recorded for an I/O failure: its kind and OS error code only. Messages of the
/// backend can quote the command line or `PATH`, which errors never carry.
fn describe(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(code) => format!("{} (os error {code})", e.kind()),
        None => e.kind().to_string(),
    }
}

/// node-pty reports a missing program by errno or message; `ConPTY`'s message is "The system
/// cannot find the file specified" and `portable-pty`'s own lookup says "does not exist".
fn is_not_found(e: &io::Error) -> bool {
    if e.kind() == io::ErrorKind::NotFound {
        return true;
    }
    let msg = e.to_string().to_lowercase();
    [
        "enoent",
        "not found",
        "no such file",
        "cannot find",
        "does not exist",
        "doesn't exist",
    ]
    .iter()
    .any(|p| msg.contains(p))
}

fn live_is_directory(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_dir())
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Node's `path.resolve(cwd, p)`: `p` against `cwd`, with `.` and `..` resolved lexically.
fn resolve(cwd: &Path, p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in cwd.join(p).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !out.has_root() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// POSIX only: the program as an absolute or relative path (resolved against `cwd`, where the
/// child starts), or a bare name on the shell's `PATH` (relative entries against `cwd`).
fn program_exists(
    exe: &Path,
    cwd: &Path,
    env: &BTreeMap<String, String>,
    separator: char,
    check: &dyn Fn(&Path) -> bool,
) -> bool {
    if exe.is_absolute() || exe.as_os_str().as_encoded_bytes().contains(&b'/') {
        return check(&resolve(cwd, exe));
    }
    env.get("PATH")
        .map_or("", String::as_str)
        .split(separator)
        .any(|dir| !dir.is_empty() && check(&resolve(cwd, &Path::new(dir).join(exe))))
}

impl PtyPort for PortablePty {
    fn spawn(
        &self,
        shell: &ShellSpec,
        options: &PtySpawnOptions,
        opts: &CallOptions,
    ) -> Result<Box<dyn PtyHandle>> {
        opts.cancel.check()?;
        let exe = shell.executable.as_path();
        if exe.as_os_str().is_empty() || has_nul(exe) {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "pty.shell.invalid",
                "The shell executable is invalid.",
            ));
        }
        if shell.args.iter().any(|a| a.contains('\0')) {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "pty.args.invalid",
                "Shell arguments contain NUL.",
            ));
        }
        let (cols, rows) = (options.cols, options.rows);
        if !valid_size(cols) || !valid_size(rows) {
            return Err(size_invalid());
        }
        let cwd = options.cwd.as_path();
        if cwd.as_os_str().is_empty() || has_nul(cwd) {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "pty.cwd.invalid",
                "The working directory is invalid.",
            ));
        }
        if !(self.is_directory)(cwd) {
            return Err(fail(
                ErrorCode::NotFound,
                "pty.cwd.missing",
                "The working directory does not exist.",
            )
            .with_path(cwd.to_string_lossy()));
        }
        let env = build_pty_env(self.env.as_ref(), &options.env)?;
        let platform = self.env.platform();
        let missing = || {
            fail(
                ErrorCode::NotFound,
                "pty.shell.missing",
                "The shell executable was not found.",
            )
            .with_path(exe.to_string_lossy())
        };
        if platform != Platform::Win32
            && !program_exists(
                exe,
                cwd,
                &env,
                self.env.path_separator().as_char(),
                self.is_executable.as_ref(),
            )
        {
            return Err(missing());
        }

        let backend = self.backend()?;
        let shared = Arc::new(Shared::new());
        let request = PtyBackendSpawn {
            file: exe,
            args: &shell.args,
            cols,
            rows,
            cwd,
            env: &env,
        };
        let events = PtyEvents {
            shared: Arc::clone(&shared),
        };
        let proc = backend.spawn(&request, events).map_err(|e| {
            let error = if is_not_found(&e) {
                missing()
            } else {
                fail(
                    ErrorCode::Io,
                    "pty.spawn.failed",
                    "The terminal could not be started.",
                )
            };
            error.with_cause_message(describe(&e))
        })?;
        let pid = proc.pid();
        tracing::debug!(pid, cols, rows, "pty.spawned");
        let core = Arc::new(Core {
            proc,
            shared: Arc::clone(&shared),
            signals: platform != Platform::Win32,
        });
        let weak = Arc::downgrade(&core);
        let registration = opts.cancel.on_cancel(move |_| {
            if let Some(core) = weak.upgrade() {
                core.kill(PtySignal::Kill);
            }
        });
        {
            let mut state = lock(&shared.state);
            if state.exited.is_none() {
                state.cancel = Some(registration);
            } else {
                drop(state);
                drop(registration);
            }
        }
        Ok(Box::new(Session {
            core,
            pid,
            size: Mutex::new((cols, rows)),
            defer: Arc::clone(&self.defer),
        }))
    }
}

/// The process side of a session; the cancellation callback holds it weakly.
struct Core {
    proc: Box<dyn PtyBackendProcess>,
    shared: Arc<Shared>,
    /// False on Windows, where `ConPTY` has no signals.
    signals: bool,
}

impl Core {
    fn kill(&self, signal: PtySignal) {
        if self.shared.exited().is_some() {
            return;
        }
        // Already gone or not killable: kill is best effort and idempotent.
        let _ = self.proc.kill(self.signals.then_some(signal));
    }
}

impl Drop for Core {
    /// Dropping the handle of a live session hangs it up, as closing a terminal window does.
    fn drop(&mut self) {
        self.kill(PtySignal::Hup);
    }
}

struct Session {
    core: Arc<Core>,
    pid: u32,
    size: Mutex<(u16, u16)>,
    defer: Defer,
}

impl PtyHandle for Session {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn cols(&self) -> u16 {
        lock(&self.size).0
    }

    fn rows(&self) -> u16 {
        lock(&self.size).1
    }

    fn on_data(&self, listener: PtyDataListener) -> Release {
        let shared = &self.core.shared;
        let id = {
            let mut state = lock(&shared.state);
            if state.exited.is_some() {
                return Release::noop();
            }
            let id = state.next_id;
            state.next_id += 1;
            state.data.push((id, Arc::from(listener)));
            id
        };
        let weak = Arc::downgrade(shared);
        Release::new(move || {
            if let Some(shared) = weak.upgrade() {
                let removed: Vec<_> = {
                    let mut state = lock(&shared.state);
                    let (removed, kept) = std::mem::take(&mut state.data)
                        .into_iter()
                        .partition(|(i, _)| *i == id);
                    state.data = kept;
                    removed
                };
                drop(removed);
            }
        })
    }

    fn on_exit(&self, listener: PtyExitListener) -> Release {
        let shared = &self.core.shared;
        let mut state = lock(&shared.state);
        if let Some(exit) = state.exited {
            drop(state);
            let slot = Arc::new(Mutex::new(Some(listener)));
            let pending = Arc::clone(&slot);
            (self.defer)(Box::new(move || {
                let listener = lock(&pending).take();
                if let Some(listener) = listener {
                    listener(exit);
                }
            }));
            return Release::new(move || {
                let listener = lock(&slot).take();
                drop(listener);
            });
        }
        let id = state.next_id;
        state.next_id += 1;
        state.exit.push((id, listener));
        drop(state);
        let weak = Arc::downgrade(shared);
        Release::new(move || {
            if let Some(shared) = weak.upgrade() {
                let removed: Vec<_> = {
                    let mut state = lock(&shared.state);
                    let (removed, kept) = std::mem::take(&mut state.exit)
                        .into_iter()
                        .partition(|(i, _)| *i == id);
                    state.exit = kept;
                    removed
                };
                drop(removed);
            }
        })
    }

    fn exit(&self) -> BoxFuture<'static, PtyExit> {
        let shared = Arc::clone(&self.core.shared);
        Box::pin(async move {
            // Nothing is ever sent: the channel closes at the exit.
            let _ = shared.exit_rx.recv().await;
            let exit = shared.exited();
            debug_assert!(
                exit.is_some(),
                "invariant: the exit channel closes after the exit"
            );
            exit.unwrap_or(PtyExit {
                exit_code: -1,
                signal: None,
            })
        })
    }

    fn write(&self, data: &str) -> Result<()> {
        if self.core.shared.exited().is_some() {
            return Err(ended());
        }
        self.core.proc.write(data).map_err(|e| {
            fail(
                ErrorCode::Io,
                "pty.write.failed",
                "Writing to the terminal failed.",
            )
            .with_cause_message(describe(&e))
        })
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        if !valid_size(cols) || !valid_size(rows) {
            return Err(size_invalid());
        }
        if self.core.shared.exited().is_some() {
            return Err(ended());
        }
        self.core.proc.resize(cols, rows).map_err(|e| {
            fail(
                ErrorCode::Io,
                "pty.resize.failed",
                "Resizing the terminal failed.",
            )
            .with_cause_message(describe(&e))
        })?;
        *lock(&self.size) = (cols, rows);
        Ok(())
    }

    fn kill(&self, signal: PtySignal) {
        self.core.kill(signal);
    }
}

#[cfg(test)]
mod tests;
