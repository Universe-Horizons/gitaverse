//! `RealProcessSpawner` (port of `real-spawner.ts`, from `gitaverse-git-exec`'s
//! `tests/common`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
#[cfg(unix)]
use std::time::Duration;

use futures_lite::{AsyncReadExt as _, AsyncWriteExt as _};
use gitaverse_kernel::{
    AppError, BoxFuture, BoxStream, CallOptions, ErrorCode, Message, Result, TimerSource as _,
};
use gitaverse_ports::{
    ChildControl, ChildProcessHandle, KillMode, ProcessExit, ProcessSpawnerPort, ProcessSpec,
    ProcessStdin,
};

use super::clock::RealClock;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn is_executable_file(p: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(p) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Resolves `executable` on the child's own `PATH` (`Path` on Windows, trying `.exe` first);
/// a path with a separator is used as is.
fn resolve_on_path(executable: &Path, env: &BTreeMap<String, String>) -> Option<PathBuf> {
    if executable.is_absolute() || executable.components().count() > 1 {
        return is_executable_file(executable).then(|| executable.to_path_buf());
    }
    let path = env.get("PATH").or_else(|| env.get("Path"))?;
    let exts: &[&str] = if cfg!(windows) { &[".exe", ""] } else { &[""] };
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| {
            exts.iter().map(move |ext| {
                let mut name = executable.as_os_str().to_owned();
                name.push(ext);
                dir.join(name)
            })
        })
        .find(|candidate| is_executable_file(candidate))
}

#[cfg(unix)]
fn signal_name(n: i32) -> String {
    match n {
        1 => "SIGHUP".to_owned(),
        2 => "SIGINT".to_owned(),
        6 => "SIGABRT".to_owned(),
        9 => "SIGKILL".to_owned(),
        11 => "SIGSEGV".to_owned(),
        13 => "SIGPIPE".to_owned(),
        15 => "SIGTERM".to_owned(),
        other => format!("SIG{other}"),
    }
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
        Err(_) => ProcessExit {
            code: None,
            signal: Some("SIGKILL".to_owned()),
        },
    }
}

struct RealControl {
    pid: u32,
    stdin: async_lock::Mutex<Option<async_process::ChildStdin>>,
    close_requested: AtomicBool,
    exited: Arc<AtomicBool>,
    tree_killed: AtomicBool,
}

#[cfg(unix)]
fn signal_group(pid: u32, signal: rustix::process::Signal) {
    if let Some(pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process_group(pid, signal);
    }
}

#[cfg(unix)]
fn signal_process(pid: u32, signal: rustix::process::Signal) {
    if let Some(pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process(pid, signal);
    }
}

impl ChildControl for RealControl {
    fn write_stdin<'a>(&'a self, data: &'a [u8]) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let mut guard = self.stdin.lock().await;
            if let Some(stdin) = guard.as_mut() {
                let _ = stdin.write_all(data).await;
                let _ = stdin.flush().await;
            }
            if self.close_requested.load(Ordering::SeqCst) {
                *guard = None;
            }
        })
    }

    fn close_stdin(&self) {
        self.close_requested.store(true, Ordering::SeqCst);
        if let Some(mut guard) = self.stdin.try_lock() {
            *guard = None;
        }
    }

    fn kill(&self, mode: KillMode) {
        if self.exited.load(Ordering::SeqCst) {
            return;
        }
        #[cfg(unix)]
        {
            use rustix::process::Signal;
            match mode {
                KillMode::Graceful => signal_process(self.pid, Signal::TERM),
                KillMode::Tree => {
                    if self.tree_killed.swap(true, Ordering::SeqCst) {
                        return;
                    }
                    signal_group(self.pid, Signal::TERM);
                    let pid = self.pid;
                    let exited = Arc::clone(&self.exited);
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(500));
                        if !exited.load(Ordering::SeqCst) {
                            signal_group(pid, Signal::KILL);
                        }
                    });
                }
            }
        }
        #[cfg(windows)]
        {
            if mode == KillMode::Tree && self.tree_killed.swap(true, Ordering::SeqCst) {
                return;
            }
            let mut cmd = std::process::Command::new("taskkill");
            cmd.args(["/PID", &self.pid.to_string()]);
            if mode == KillMode::Tree {
                cmd.args(["/T", "/F"]);
            }
            let _ = cmd
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (mode, &self.tree_killed);
        }
    }
}

fn pipe_stream<R>(pipe: R) -> BoxStream<'static, Vec<u8>>
where
    R: futures_lite::AsyncRead + Unpin + Send + 'static,
{
    Box::pin(futures_lite::stream::unfold(pipe, |mut pipe| async move {
        let mut buf = vec![0u8; 64 * 1024];
        match pipe.read(&mut buf).await {
            Ok(0) | Err(_) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((buf, pipe))
            }
        }
    }))
}

/// Real process spawner for the integration tests (see the [module docs](super)).
#[derive(Debug, Clone)]
pub struct RealProcessSpawner {
    /// Every spawned argv, for assertions.
    pub spawned: Arc<Mutex<Vec<Vec<String>>>>,
    clock: RealClock,
}

impl Default for RealProcessSpawner {
    fn default() -> Self {
        Self::new()
    }
}

impl RealProcessSpawner {
    /// A spawner with its own clock for [`CallOptions::timeout`].
    pub fn new() -> Self {
        Self::with_clock(&RealClock::new())
    }

    /// A spawner measuring timeouts on `clock`.
    pub fn with_clock(clock: &RealClock) -> Self {
        Self {
            spawned: Arc::default(),
            clock: clock.clone(),
        }
    }

    /// Number of processes spawned so far.
    pub fn spawned_count(&self) -> usize {
        lock(&self.spawned).len()
    }

    /// Every spawned argv so far.
    pub fn spawned_args(&self) -> Vec<Vec<String>> {
        lock(&self.spawned).clone()
    }
}

impl ProcessSpawnerPort for RealProcessSpawner {
    fn spawn(&self, spec: &ProcessSpec, opts: &CallOptions) -> Result<ChildProcessHandle> {
        if let Some(reason) = opts.cancel.reason() {
            return Err(reason);
        }
        let Some(resolved) = resolve_on_path(&spec.executable, &spec.env) else {
            return Err(AppError::new(
                ErrorCode::NotFound,
                Message::new("test.spawn.notFound", "not found"),
            )
            .with_path(spec.executable.to_string_lossy()));
        };
        let mut cmd = std::process::Command::new(resolved);
        cmd.args(&spec.args).env_clear().envs(&spec.env);
        if let Some(cwd) = &spec.cwd {
            cmd.current_dir(cwd);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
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
        let mut child = cmd.spawn().map_err(|e| {
            let code = if e.kind() == std::io::ErrorKind::NotFound {
                ErrorCode::NotFound
            } else {
                ErrorCode::Io
            };
            AppError::new(code, Message::new("test.spawn.failed", "spawn failed")).with_cause(&e)
        })?;
        lock(&self.spawned).push(spec.args.clone());
        let pid = child.id();
        let stdout = child.stdout.take().map_or_else(
            || -> BoxStream<'static, Vec<u8>> { Box::pin(futures_lite::stream::empty()) },
            pipe_stream,
        );
        let stderr = child.stderr.take().map_or_else(
            || -> BoxStream<'static, Vec<u8>> { Box::pin(futures_lite::stream::empty()) },
            pipe_stream,
        );
        let mut stdin = child.stdin.take();
        if let ProcessStdin::Bytes(bytes) = &spec.stdin
            && let Some(mut pipe) = stdin.take()
        {
            let bytes = bytes.clone();
            std::thread::spawn(move || {
                futures_lite::future::block_on(async move {
                    let _ = pipe.write_all(&bytes).await;
                    let _ = pipe.close().await;
                });
            });
        }
        let exited = Arc::new(AtomicBool::new(false));
        let control = Arc::new(RealControl {
            pid,
            stdin: async_lock::Mutex::new(stdin),
            close_requested: AtomicBool::new(false),
            exited: Arc::clone(&exited),
            tree_killed: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&control);
        let on_cancel = opts.cancel.on_cancel(move |_| {
            if let Some(control) = weak.upgrade() {
                control.kill(KillMode::Tree);
            }
        });
        let deadline = opts.timeout.map(|timeout| {
            let weak = Arc::downgrade(&control);
            self.clock.set_timeout(
                timeout,
                Box::new(move || {
                    if let Some(control) = weak.upgrade() {
                        control.kill(KillMode::Tree);
                    }
                }),
            )
        });
        let exit = async move {
            let status = child.status().await;
            exited.store(true, Ordering::SeqCst);
            drop(on_cancel);
            drop(deadline);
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

/// Whether process `pid` is still alive (POSIX; always `false` elsewhere).
pub fn is_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .is_some_and(|p| rustix::process::test_kill_process(p).is_ok())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_executables_on_the_child_path_only() {
        let dir = tempfile::tempdir().unwrap();
        let env: BTreeMap<String, String> = [(
            "PATH".to_owned(),
            format!("relative:{}", dir.path().display()),
        )]
        .into_iter()
        .collect();
        assert_eq!(resolve_on_path(Path::new("tool"), &env), None);
        let tool = dir.path().join("tool");
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            // Not executable yet.
            assert_eq!(resolve_on_path(Path::new("tool"), &env), None);
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(resolve_on_path(Path::new("tool"), &env), Some(tool.clone()));
        }
        assert_eq!(resolve_on_path(Path::new("tool"), &BTreeMap::new()), None);
        assert_eq!(resolve_on_path(&dir.path().join("missing"), &env), None);
    }

    #[test]
    fn exit_records_the_code_or_the_signal() {
        let failed: std::io::Result<std::process::ExitStatus> = Err(std::io::Error::other("lost"));
        assert_eq!(exit_of(&failed).signal.as_deref(), Some("SIGKILL"));
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt as _;
            let killed = Ok(std::process::ExitStatus::from_raw(9));
            assert_eq!(exit_of(&killed).signal.as_deref(), Some("SIGKILL"));
            let ok = Ok(std::process::ExitStatus::from_raw(3 << 8));
            assert_eq!(exit_of(&ok).code, Some(3));
            for (n, name) in [
                (1, "SIGHUP"),
                (2, "SIGINT"),
                (6, "SIGABRT"),
                (11, "SIGSEGV"),
            ] {
                assert_eq!(signal_name(n), name);
            }
            assert_eq!(signal_name(13), "SIGPIPE");
            assert_eq!(signal_name(15), "SIGTERM");
            assert_eq!(signal_name(31), "SIG31");
        }
    }

    #[test]
    fn a_cancelled_call_spawns_nothing() {
        let spawner = RealProcessSpawner::new();
        let opts = CallOptions::default();
        opts.cancel.cancel();
        let spec = ProcessSpec {
            executable: PathBuf::from("git"),
            ..ProcessSpec::default()
        };
        let e = spawner.spawn(&spec, &opts).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Cancelled);
        assert_eq!(spawner.spawned_count(), 0);
        assert!(!is_alive(u32::MAX));
    }
}
