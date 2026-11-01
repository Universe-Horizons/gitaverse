//! `ProcessSpawnerPort` on `async-process` (port of `process/node-process-spawner.ts`).

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::AsyncWriteExt as _;
use gitaverse_kernel::{
    AppError, BoxFuture, BoxStream, CallOptions, ErrorCode, Message, Release, Result, TimerSource,
};
use gitaverse_ports::{
    ChildControl, ChildProcessHandle, KillMode, Platform, ProcessExit, ProcessSpawnerPort,
    ProcessSpec, ProcessStdin,
};

use super::pipe::{DiscardSlot, PipeStream};
use super::resolve::{ExecutableProbe, LiveProbe, resolve_executable};
use crate::clock::SystemClock;
use crate::env::host_platform;
use crate::internal::errors::errno_name;
use crate::internal::lock;

/// Options of [`OsProcessSpawner`].
#[derive(Clone)]
pub struct OsProcessSpawnerOptions {
    /// After a [`KillMode::Tree`] kill on POSIX, the process group gets `SIGTERM` first and
    /// `SIGKILL` after this long (default 2 s), so git can remove its lock files.
    pub kill_grace: Duration,
    /// Clock of the kill grace period and of `CallOptions::timeout` (default: a
    /// [`SystemClock`]).
    pub clock: Option<Arc<dyn TimerSource>>,
}

impl Default for OsProcessSpawnerOptions {
    fn default() -> Self {
        Self {
            kill_grace: Duration::from_secs(2),
            clock: None,
        }
    }
}

impl fmt::Debug for OsProcessSpawnerOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsProcessSpawnerOptions")
            .field("kill_grace", &self.kill_grace)
            .field("clock", &self.clock.is_some())
            .finish()
    }
}

fn invalid_spec() -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "error.process.invalidSpec",
            "Process arguments and environment must not contain NUL bytes.",
        ),
    )
}

fn executable_not_found(executable: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new(
            "error.process.executableNotFound",
            "Program not found: {executable}",
        )
        .with_param("executable", executable),
    )
    .with_path(executable)
    .with_detail("executable", executable)
}

fn cwd_not_found(executable: &str, cwd: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new(
            "error.process.cwdNotFound",
            "Working directory not found: {path}",
        )
        .with_param("path", cwd),
    )
    .with_path(cwd)
    .with_detail("executable", executable)
}

fn spawn_failed(executable: &str, cause: &std::io::Error) -> AppError {
    let errno = errno_name(cause).unwrap_or("unknown");
    AppError::new(
        ErrorCode::Io,
        Message::new(
            "error.process.spawnFailed",
            "Could not start {executable} ({errno}).",
        )
        .with_param("executable", executable)
        .with_param("errno", errno),
    )
    .retryable(matches!(errno, "EAGAIN" | "EMFILE" | "ENFILE"))
    .with_detail("executable", executable)
    .with_detail("errno", errno)
    .with_cause(cause)
}

fn has_nul(s: &str) -> bool {
    s.contains('\0')
}

fn spec_has_nul(spec: &ProcessSpec) -> bool {
    has_nul(&spec.executable.to_string_lossy())
        || spec.args.iter().any(|a| has_nul(a))
        || spec
            .env
            .iter()
            .any(|(k, v)| has_nul(k) || has_nul(v) || k.contains('='))
        || spec
            .cwd
            .as_ref()
            .is_some_and(|c| has_nul(&c.to_string_lossy()))
}

/// Starts child processes without a shell.
///
/// - The executable is resolved on the `PATH` of `spec.env` (never the parent's), the
///   environment is exactly `spec.env`, arguments are passed verbatim.
/// - On POSIX every child leads its own process group, so [`KillMode::Tree`] reaches
///   grandchildren (`SIGTERM`, then `SIGKILL` after `kill_grace`); on Windows `taskkill /T /F`
///   kills the tree. `spec.windows_hide` (`None` or `Some(true)`) sets `CREATE_NO_WINDOW`.
/// - stdout and stderr are back-pressured streams (see the module `pipe`).
/// - `opts.cancel` (and `opts.timeout`) kill the tree; `exit` still resolves.
#[derive(Clone)]
pub struct OsProcessSpawner {
    kill_grace: Duration,
    clock: Arc<dyn TimerSource>,
    platform: Platform,
    probe: Arc<dyn ExecutableProbe>,
}

impl fmt::Debug for OsProcessSpawner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsProcessSpawner")
            .field("kill_grace", &self.kill_grace)
            .field("platform", &self.platform)
            .finish_non_exhaustive()
    }
}

impl Default for OsProcessSpawner {
    fn default() -> Self {
        Self::new()
    }
}

impl OsProcessSpawner {
    /// A spawner with the default options.
    pub fn new() -> Self {
        Self::with_options(OsProcessSpawnerOptions::default())
    }

    /// A spawner with `options`.
    pub fn with_options(options: OsProcessSpawnerOptions) -> Self {
        Self {
            kill_grace: options.kill_grace,
            clock: options
                .clock
                .unwrap_or_else(|| Arc::new(SystemClock::new())),
            platform: host_platform(),
            probe: Arc::new(LiveProbe),
        }
    }
}

#[cfg(unix)]
fn signal_name(n: i32) -> String {
    use rustix::process::Signal as S;
    let table = [
        (S::HUP, "SIGHUP"),
        (S::INT, "SIGINT"),
        (S::QUIT, "SIGQUIT"),
        (S::ILL, "SIGILL"),
        (S::TRAP, "SIGTRAP"),
        (S::ABORT, "SIGABRT"),
        (S::BUS, "SIGBUS"),
        (S::FPE, "SIGFPE"),
        (S::KILL, "SIGKILL"),
        (S::USR1, "SIGUSR1"),
        (S::SEGV, "SIGSEGV"),
        (S::USR2, "SIGUSR2"),
        (S::PIPE, "SIGPIPE"),
        (S::ALARM, "SIGALRM"),
        (S::TERM, "SIGTERM"),
        (S::CHILD, "SIGCHLD"),
        (S::CONT, "SIGCONT"),
        (S::STOP, "SIGSTOP"),
        (S::TSTP, "SIGTSTP"),
        (S::XCPU, "SIGXCPU"),
        (S::XFSZ, "SIGXFSZ"),
        (S::SYS, "SIGSYS"),
    ];
    table
        .iter()
        .find(|(s, _)| s.as_raw() == n)
        .map_or_else(|| format!("SIG{n}"), |(_, name)| (*name).to_owned())
}

fn exit_of(status: &std::io::Result<std::process::ExitStatus>) -> ProcessExit {
    match status {
        Ok(status) => {
            #[cfg(unix)]
            let signal = {
                use std::os::unix::process::ExitStatusExt as _;
                status.signal().map(signal_name)
            };
            #[cfg(not(unix))]
            let signal = None;
            ProcessExit {
                code: status.code(),
                signal,
            }
        }
        // The status could not be read (the reaper failed): report a killed child.
        Err(_) => ProcessExit {
            code: None,
            signal: Some("SIGKILL".to_owned()),
        },
    }
}

#[cfg(unix)]
fn pid_of(pid: u32) -> Option<rustix::process::Pid> {
    i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
}

/// Stdin, termination and the exit flag of one child.
struct OsChildControl {
    pid: u32,
    platform: Platform,
    kill_grace: Duration,
    clock: Arc<dyn TimerSource>,
    stdin: async_lock::Mutex<Option<async_process::ChildStdin>>,
    stdin_closed: AtomicBool,
    exited: Arc<AtomicBool>,
    tree_killed: AtomicBool,
    child: Arc<Mutex<async_process::Child>>,
}

impl OsChildControl {
    /// `SIGTERM` (POSIX) or `TerminateProcess` (Windows) to the child itself.
    fn kill_graceful(&self) {
        if self.exited.load(Ordering::SeqCst) {
            return;
        }
        #[cfg(unix)]
        if let Some(pid) = pid_of(self.pid) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
            return;
        }
        let _ = lock(&self.child).kill();
    }

    fn kill_tree(&self) {
        if self.tree_killed.swap(true, Ordering::SeqCst) {
            return;
        }
        if self.platform == Platform::Win32 {
            self.taskkill();
        } else {
            self.kill_group();
        }
    }

    /// `SIGTERM` to the process group, `SIGKILL` after the grace period.
    #[cfg(unix)]
    fn kill_group(&self) {
        use rustix::process::Signal;
        // The group outlives its leader while grandchildren run, so it is signalled even after
        // the direct child exited; an error means the group is already gone.
        let Some(pid) = pid_of(self.pid) else {
            return;
        };
        if rustix::process::kill_process_group(pid, Signal::TERM).is_err() {
            if !self.exited.load(Ordering::SeqCst) {
                let _ = rustix::process::kill_process(pid, Signal::KILL);
            }
            return;
        }
        // The timer holds a clone of the clock: a clock's pending timers die with its last
        // clone, and the escalation must fire even when the spawner and every child handle are
        // dropped within the grace period (Node's unref'd timer fired while the process lived).
        let keep_alive = Arc::clone(&self.clock);
        self.clock
            .set_timeout(
                self.kill_grace,
                Box::new(move || {
                    let _ = rustix::process::kill_process_group(pid, Signal::KILL);
                    drop(keep_alive);
                }),
            )
            .detach();
    }

    /// No process groups without POSIX: the tree is killed as on Windows.
    #[cfg(not(unix))]
    fn kill_group(&self) {
        let _ = (&self.clock, self.kill_grace);
        self.taskkill();
    }

    fn taskkill(&self) {
        if self.exited.load(Ordering::SeqCst) {
            return;
        }
        let mut cmd = std::process::Command::new("taskkill");
        cmd.args(["/PID", &self.pid.to_string(), "/T", "/F"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if cmd.spawn().is_err() {
            let _ = lock(&self.child).kill();
        }
    }
}

impl ChildControl for OsChildControl {
    /// Resolves once `data` is handed to the OS, or at once when stdin is closed (a child that
    /// exited before reading its input is not an error).
    fn write_stdin<'a>(&'a self, data: &'a [u8]) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if self.stdin_closed.load(Ordering::SeqCst) {
                return;
            }
            let mut guard = self.stdin.lock().await;
            if let Some(stdin) = guard.as_mut() {
                let ok = stdin.write_all(data).await.is_ok() && stdin.flush().await.is_ok();
                if !ok {
                    *guard = None;
                }
            }
            if self.stdin_closed.load(Ordering::SeqCst) {
                *guard = None;
            }
        })
    }

    /// Ends stdin (after a write in flight); idempotent.
    fn close_stdin(&self) {
        if self.stdin_closed.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(mut guard) = self.stdin.try_lock() {
            *guard = None;
        }
    }

    /// [`KillMode::Graceful`]: `SIGTERM` to the child. [`KillMode::Tree`]: the whole process
    /// tree. Never fails.
    fn kill(&self, mode: KillMode) {
        match mode {
            KillMode::Graceful => self.kill_graceful(),
            KillMode::Tree => self.kill_tree(),
        }
    }
}

impl ProcessSpawnerPort for OsProcessSpawner {
    /// # Errors
    ///
    /// `Cancelled` (or `Timeout`) when `opts.cancel` already fired, `InvalidArgument` for NUL
    /// bytes in the spec or `=` in a variable name, `NotFound` when the executable or `cwd`
    /// does not exist, `Io` when the OS refuses to start the process.
    fn spawn(&self, spec: &ProcessSpec, opts: &CallOptions) -> Result<ChildProcessHandle> {
        if let Some(reason) = opts.cancel.reason() {
            return Err(reason);
        }
        if spec_has_nul(spec) {
            return Err(invalid_spec());
        }
        let executable = spec.executable.to_string_lossy().into_owned();
        let cwd: PathBuf = match &spec.cwd {
            Some(cwd) => cwd.clone(),
            None => std::env::current_dir().unwrap_or_default(),
        };
        let cwd_text = cwd.to_string_lossy().into_owned();
        if !std::fs::metadata(&cwd).is_ok_and(|m| m.is_dir()) {
            return Err(cwd_not_found(&executable, &cwd_text));
        }
        let Some(resolved) = resolve_executable(
            &executable,
            &spec.env,
            &cwd_text,
            self.platform,
            self.probe.as_ref(),
        ) else {
            return Err(executable_not_found(&executable));
        };

        let mut cmd = std::process::Command::new(Path::new(&resolved));
        // The Anthropic credentials never reach a child, whatever the caller built
        // (gitaverse_kernel::env, ADR-0007).
        cmd.args(&spec.args)
            .env_clear()
            .envs(
                spec.env
                    .iter()
                    .filter(|(name, _)| !gitaverse_kernel::env::is_scrubbed_var(name)),
            )
            .current_dir(&cwd);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        if spec.windows_hide.unwrap_or(true) {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        // async-process tracks the stdio configuration itself (a converted `std` command keeps
        // none of it).
        let mut cmd = async_process::Command::from(cmd);
        cmd.stdin(match spec.stdin {
            ProcessStdin::Ignore => std::process::Stdio::null(),
            ProcessStdin::Pipe | ProcessStdin::Bytes(_) => std::process::Stdio::piped(),
        });
        cmd.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| spawn_failed(&executable, &e))?;
        let pid = child.id();

        let stdout_slot = Arc::new(DiscardSlot::default());
        let stderr_slot = Arc::new(DiscardSlot::default());
        let stdout: BoxStream<'static, Vec<u8>> = match child.stdout.take() {
            Some(pipe) => Box::pin(PipeStream::new(pipe, Arc::clone(&stdout_slot))),
            None => Box::pin(futures_lite::stream::empty()),
        };
        let stderr: BoxStream<'static, Vec<u8>> = match child.stderr.take() {
            Some(pipe) => Box::pin(PipeStream::new(pipe, Arc::clone(&stderr_slot))),
            None => Box::pin(futures_lite::stream::empty()),
        };
        let mut stdin = child.stdin.take();
        let mut stdin_closed = false;
        if let ProcessStdin::Bytes(bytes) = &spec.stdin {
            stdin_closed = true;
            if let Some(mut pipe) = stdin.take() {
                let bytes = bytes.clone();
                // Fed next to the consumer reading the output: a child may answer before it
                // read all of its input.
                blocking::unblock(move || {
                    futures_lite::future::block_on(async move {
                        let _ = pipe.write_all(&bytes).await;
                        let _ = pipe.close().await;
                    });
                })
                .detach();
            }
        }
        let status = child.status();
        let exited = Arc::new(AtomicBool::new(false));
        let control = Arc::new(OsChildControl {
            pid,
            platform: self.platform,
            kill_grace: self.kill_grace,
            clock: Arc::clone(&self.clock),
            stdin: async_lock::Mutex::new(stdin),
            stdin_closed: AtomicBool::new(stdin_closed),
            exited: Arc::clone(&exited),
            tree_killed: AtomicBool::new(false),
            child: Arc::new(Mutex::new(child)),
        });
        let mut releases: Vec<Release> = Vec::new();
        let weak = Arc::downgrade(&control);
        releases.push(opts.cancel.on_cancel(move |_| {
            if let Some(control) = weak.upgrade() {
                control.kill(KillMode::Tree);
            }
        }));
        if let Some(timeout) = opts.timeout {
            let weak = Arc::downgrade(&control);
            releases.push(self.clock.set_timeout(
                timeout,
                Box::new(move || {
                    if let Some(control) = weak.upgrade() {
                        control.kill(KillMode::Tree);
                    }
                }),
            ));
        }
        let exit = async move {
            let drains = futures_lite::future::or(
                async {
                    stdout_slot.drain_forever().await;
                    Ok(std::process::ExitStatus::default())
                },
                async {
                    stderr_slot.drain_forever().await;
                    Ok(std::process::ExitStatus::default())
                },
            );
            let status: std::io::Result<std::process::ExitStatus> =
                futures_lite::future::or(status, drains).await;
            exited.store(true, Ordering::SeqCst);
            drop(releases);
            exit_of(&status)
        };
        Ok(ChildProcessHandle {
            pid: Some(pid),
            stdout,
            stderr,
            exit: Box::pin(exit),
            control,
        })
    }
}
