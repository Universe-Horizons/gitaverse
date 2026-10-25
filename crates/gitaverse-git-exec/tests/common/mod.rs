//! Real-OS test doubles for the real-git suites (port of `src/__fixtures__/real-spawner.ts`,
//! `real-os.ts`, `int-stack.ts` and the parts of `@gitaverse/git-fixtures`' `RepoFixture` the
//! suites use). The production spawner lives in the OS adapter (wave 3); these mirror its
//! contract: no shell, the exact environment, a process group per child on POSIX and a tree
//! kill reaching grandchildren.

#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test binary uses a different subset of these helpers"
)]

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_lite::AsyncReadExt;
use futures_lite::AsyncWriteExt;
use gitaverse_domain::{ObjectFormat, RepoId, RepoPath, RepositoryInfo};
use gitaverse_git_exec::{
    ClassMax, EnvPolicy, GitExecutor, GitExecutorDeps, GitInstallation, GitLocator, GitLocatorDeps,
    ProcessScheduler, ProcessSchedulerOptions, StderrClassifier,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, NoopMetrics, Release, Result, TimerSource,
};
use gitaverse_ports::{
    ChildControl, ChildProcessHandle, ClockPort, DirEntry, EnvPort, FileKind, FileStat,
    FileSystemPort, KillMode, PathSeparator, Platform, ProcessExit, ProcessSpawnerPort,
    ProcessSpec, ProcessStdin, RemoveOptions,
};
use gitaverse_test_support::git_env::{GitRun, IsolatedGitEnv};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

// ---- RealClock ----

type TimerCallback = Box<dyn FnOnce() + Send>;

struct ClockState {
    next_id: u64,
    timers: BTreeMap<(Instant, u64), TimerCallback>,
}

struct ClockInner {
    start: Instant,
    state: Mutex<ClockState>,
    cv: Condvar,
}

/// Wall and monotonic clock with timers run on one background thread.
#[derive(Clone)]
pub struct RealClock {
    inner: Arc<ClockInner>,
}

impl RealClock {
    pub fn new() -> Self {
        let inner = Arc::new(ClockInner {
            start: Instant::now(),
            state: Mutex::new(ClockState {
                next_id: 0,
                timers: BTreeMap::new(),
            }),
            cv: Condvar::new(),
        });
        let weak = Arc::downgrade(&inner);
        std::thread::spawn(move || timer_loop(&weak));
        Self { inner }
    }
}

fn timer_loop(weak: &Weak<ClockInner>) {
    loop {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let mut state = lock(&inner.state);
        let now = Instant::now();
        let due = state.timers.keys().next().copied();
        match due {
            Some(key) if key.0 <= now => {
                let callback = state.timers.remove(&key);
                drop(state);
                if let Some(callback) = callback {
                    callback();
                }
            }
            Some(key) => {
                let wait = key.0 - now;
                let _ = inner
                    .cv
                    .wait_timeout(state, wait.min(Duration::from_millis(200)));
            }
            None => {
                let _ = inner.cv.wait_timeout(state, Duration::from_millis(200));
            }
        }
    }
}

impl TimerSource for RealClock {
    fn now(&self) -> Duration {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        let key = {
            let mut state = lock(&self.inner.state);
            let id = state.next_id;
            state.next_id += 1;
            let key = (Instant::now() + delay, id);
            state.timers.insert(key, callback);
            key
        };
        self.inner.cv.notify_all();
        let weak = Arc::downgrade(&self.inner);
        Release::new(move || {
            if let Some(inner) = weak.upgrade() {
                let removed = lock(&inner.state).timers.remove(&key);
                drop(removed);
            }
        })
    }
}

impl ClockPort for RealClock {
    fn monotonic(&self) -> Duration {
        self.inner.start.elapsed()
    }

    fn set_interval(&self, period: Duration, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stopped);
        std::thread::spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                std::thread::sleep(period);
                if !flag.load(Ordering::SeqCst) {
                    callback();
                }
            }
        });
        Release::new(move || stopped.store(true, Ordering::SeqCst))
    }
}

// ---- RealEnv / RealFs ----

/// An `EnvPort` over a fixed variable map.
pub struct RealEnv {
    vars: BTreeMap<String, String>,
    home: PathBuf,
}

impl RealEnv {
    pub fn new(vars: BTreeMap<String, String>) -> Self {
        let home = PathBuf::from(vars.get("HOME").cloned().unwrap_or_default());
        Self { vars, home }
    }
}

impl EnvPort for RealEnv {
    fn platform(&self) -> Platform {
        if cfg!(windows) {
            Platform::Win32
        } else if cfg!(target_os = "macos") {
            Platform::Darwin
        } else {
            Platform::Linux
        }
    }

    fn cpu_count(&self) -> usize {
        4
    }

    fn get(&self, name: &str) -> Option<String> {
        if cfg!(windows) {
            return self
                .vars
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.clone());
        }
        self.vars.get(name).cloned()
    }

    fn home_dir(&self) -> &Path {
        &self.home
    }

    fn app_data_dir(&self) -> &Path {
        &self.home
    }

    fn tmp_dir(&self) -> &Path {
        &self.home
    }

    fn path_separator(&self) -> PathSeparator {
        self.platform().path_separator()
    }

    fn inherited(&self) -> &BTreeMap<String, String> {
        &self.vars
    }
}

fn fs_error(e: &std::io::Error) -> AppError {
    let code = if e.kind() == std::io::ErrorKind::NotFound {
        ErrorCode::NotFound
    } else {
        ErrorCode::Io
    };
    AppError::new(code, Message::new("test.fs.error", "file system error")).with_cause(e)
}

/// The read side of the real file system (enough for `GitLocator`).
pub struct RealFs;

fn ready<'a, T: Send + 'a>(value: T) -> BoxFuture<'a, T> {
    Box::pin(std::future::ready(value))
}

fn unsupported<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T>> {
    ready(Err(AppError::new(
        ErrorCode::Unsupported,
        Message::new("test.fs", "not in test fs"),
    )))
}

impl FileSystemPort for RealFs {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        ready(std::fs::read(path).map_err(|e| fs_error(&e)))
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        ready(
            std::fs::read(path)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .map_err(|e| fs_error(&e)),
        )
    }

    fn write_file_atomic<'a>(
        &'a self,
        _path: &'a Path,
        _data: &'a [u8],
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        let r = match std::fs::metadata(path) {
            Ok(m) => Ok(Some(FileStat {
                kind: if m.is_file() {
                    FileKind::File
                } else if m.is_dir() {
                    FileKind::Directory
                } else {
                    FileKind::Other
                },
                size: m.len(),
                mtime_ms: 0,
                mode: 0,
            })),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(fs_error(&e)),
        };
        ready(r)
    }

    fn read_dir<'a>(
        &'a self,
        _p: &'a Path,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        unsupported()
    }

    fn mkdirp<'a>(&'a self, _p: &'a Path, _o: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn remove<'a>(
        &'a self,
        _p: &'a Path,
        _r: &'a RemoveOptions,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn realpath<'a>(&'a self, _p: &'a Path, _o: &'a CallOptions) -> BoxFuture<'a, Result<PathBuf>> {
        unsupported()
    }

    fn rename<'a>(
        &'a self,
        _f: &'a Path,
        _t: &'a Path,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn exists<'a>(&'a self, path: &'a Path, _o: &'a CallOptions) -> BoxFuture<'a, bool> {
        ready(path.exists())
    }
}

// ---- RealProcessSpawner ----

fn resolve_on_path(executable: &Path, env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let exists = |p: &Path| p.is_file();
    if executable.is_absolute() || executable.components().count() > 1 {
        return exists(executable).then(|| executable.to_path_buf());
    }
    let path = env.get("PATH").or_else(|| env.get("Path"))?;
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| {
            let exts: &[&str] = if cfg!(windows) { &[".exe", ""] } else { &[""] };
            exts.iter()
                .map(|ext| {
                    let mut name = executable.as_os_str().to_owned();
                    name.push(ext);
                    dir.join(name)
                })
                .collect::<Vec<_>>()
        })
        .find(|candidate| exists(candidate))
}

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
                use std::os::unix::process::ExitStatusExt;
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
            let _ = mode;
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &self.pid.to_string(), "/T", "/F"])
                .status();
        }
    }
}

fn pipe_stream<R>(pipe: R) -> gitaverse_kernel::BoxStream<'static, Vec<u8>>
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

/// Real process spawner for the integration tests (see the module docs).
#[derive(Clone, Default)]
pub struct RealProcessSpawner {
    /// Every spawned argv, for assertions.
    pub spawned: Arc<Mutex<Vec<Vec<String>>>>,
    clock: Option<RealClock>,
}

impl RealProcessSpawner {
    pub fn new(clock: &RealClock) -> Self {
        Self {
            spawned: Arc::default(),
            clock: Some(clock.clone()),
        }
    }

    pub fn spawned_count(&self) -> usize {
        lock(&self.spawned).len()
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
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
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
        let stdout = pipe_stream(child.stdout.take().expect("piped stdout"));
        let stderr = pipe_stream(child.stderr.take().expect("piped stderr"));
        let mut stdin = child.stdin.take();
        if let ProcessStdin::Bytes(bytes) = &spec.stdin
            && let Some(mut pipe) = stdin.take()
        {
            let bytes = bytes.clone();
            std::thread::spawn(move || {
                smol::block_on(async move {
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
        let deadline = match (&self.clock, opts.timeout) {
            (Some(clock), Some(timeout)) => {
                let weak = Arc::downgrade(&control);
                Some(clock.set_timeout(
                    timeout,
                    Box::new(move || {
                        if let Some(control) = weak.upgrade() {
                            control.kill(KillMode::Tree);
                        }
                    }),
                ))
            }
            _ => None,
        };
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

/// Whether process `pid` is still alive.
#[cfg(unix)]
pub fn is_alive(pid: i32) -> bool {
    rustix::process::Pid::from_raw(pid)
        .is_some_and(|p| rustix::process::test_kill_process(p).is_ok())
}

/// Polls `check` every 20 ms until it holds or `timeout` passes.
pub fn eventually(timeout: Duration, mut check: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if check() {
            return true;
        }
        if start.elapsed() > timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ---- IntStack ----

/// The real-git stack: a located installation and an executor around it.
pub struct IntStack {
    pub installation: GitInstallation,
    pub locator: GitLocator,
    pub executor: GitExecutor,
    pub scheduler: ProcessScheduler,
    pub spawner: RealProcessSpawner,
    pub clock: RealClock,
}

pub fn locator_for(vars: BTreeMap<String, String>, policy: EnvPolicy) -> GitLocator {
    let clock = RealClock::new();
    GitLocator::new(GitLocatorDeps {
        env: Arc::new(RealEnv::new(vars)),
        fs: Arc::new(RealFs),
        spawner: Arc::new(RealProcessSpawner::new(&clock)),
        env_policy: policy,
    })
}

/// The fixture environment's git program, when it is an absolute path.
pub fn preferred_git(env: &IsolatedGitEnv) -> Option<String> {
    let git = PathBuf::from(env.git_program());
    git.is_absolute()
        .then(|| git.to_string_lossy().into_owned())
}

/// Locates the fixture environment's git and wires a real executor around it.
pub fn int_stack(env: &IsolatedGitEnv, extra_vars: &[(&str, &str)]) -> IntStack {
    let clock = RealClock::new();
    let spawner = RealProcessSpawner::new(&clock);
    let mut vars = env.env().clone();
    for (k, v) in extra_vars {
        vars.insert((*k).to_owned(), (*v).to_owned());
    }
    let locator = GitLocator::new(GitLocatorDeps {
        env: Arc::new(RealEnv::new(vars)),
        fs: Arc::new(RealFs),
        spawner: Arc::new(spawner.clone()),
        env_policy: EnvPolicy::default(),
    });
    let preferred = preferred_git(env);
    let installation =
        smol::block_on(locator.locate(preferred.as_deref(), &CallOptions::default()))
            .expect("git located");
    let scheduler = ProcessScheduler::new(ProcessSchedulerOptions {
        max_concurrent: 4,
        reserved_interactive: 1,
        per_repo_max: 4,
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(NoopMetrics),
        aging: None,
        class_max: ClassMax::default(),
    })
    .expect("valid scheduler options");
    let executor = GitExecutor::new(GitExecutorDeps {
        spawner: Arc::new(spawner.clone()),
        scheduler: scheduler.clone(),
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(NoopMetrics),
        classifier: Arc::new(StderrClassifier::new()),
        index_lock_retry_delay: Some(Duration::from_millis(20)),
        exit_grace: None,
    });
    IntStack {
        installation,
        locator,
        executor,
        scheduler,
        spawner,
        clock,
    }
}

// ---- Repo fixtures ----

static NEXT_REPO: AtomicU64 = AtomicU64::new(0);

/// A repository under an isolated environment (the subset of `RepoFixture` the suites use).
pub struct Repo<'e> {
    pub env: &'e IsolatedGitEnv,
    pub path: PathBuf,
    pub object_format: ObjectFormat,
    commits: HashMap<String, String>,
    pub remotes: HashMap<String, PathBuf>,
}

impl<'e> Repo<'e> {
    /// `git init` in a fresh directory.
    pub fn new(env: &'e IsolatedGitEnv) -> Self {
        Self::with_format(env, ObjectFormat::Sha1)
    }

    pub fn with_format(env: &'e IsolatedGitEnv, object_format: ObjectFormat) -> Self {
        let n = NEXT_REPO.fetch_add(1, Ordering::SeqCst);
        let path = env.root().join(format!("repo-{n}"));
        std::fs::create_dir_all(&path).expect("repository directory");
        let mut args = vec!["init", "-q"];
        if object_format == ObjectFormat::Sha256 {
            args.push("--object-format=sha256");
        }
        env.run_ok(&path, &args);
        Self {
            env,
            path,
            object_format,
            commits: HashMap::new(),
            remotes: HashMap::new(),
        }
    }

    pub fn git_dir(&self) -> PathBuf {
        self.path.join(".git")
    }

    pub fn git(&self, args: &[&str]) -> GitRun {
        self.env.run_ok(&self.path, args)
    }

    pub fn git_any(&self, args: &[&str]) -> GitRun {
        self.env.run(&self.path, args)
    }

    pub fn write(&self, rel: &str, content: impl AsRef<[u8]>) -> &Self {
        let target = self.path.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).expect("parent directories");
        }
        std::fs::write(target, content).expect("fixture file");
        self
    }

    /// Writes `files`, stages everything and commits with `message` (recorded for `oid`).
    pub fn commit(&mut self, message: &str, files: &[(&str, &[u8])]) -> &mut Self {
        for (rel, content) in files {
            self.write(rel, content);
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        let oid = self.git(&["rev-parse", "HEAD"]).stdout_text();
        self.commits.insert(message.to_owned(), oid);
        self
    }

    pub fn oid(&self, message: &str) -> String {
        self.commits[message].clone()
    }

    pub fn branch(&mut self, name: &str, checkout: bool) -> &mut Self {
        if checkout {
            self.git(&["checkout", "-q", "-b", name]);
        } else {
            self.git(&["branch", name]);
        }
        self
    }

    pub fn checkout(&mut self, name: &str) -> &mut Self {
        self.git(&["checkout", "-q", name]);
        self
    }

    pub fn orphan(&mut self, name: &str) -> &mut Self {
        self.git(&["checkout", "-q", "--orphan", name]);
        self.git(&["rm", "-rfq", "--ignore-unmatch", "."]);
        self
    }

    pub fn detach(&mut self) -> &mut Self {
        self.git(&["checkout", "-q", "--detach"]);
        self
    }

    /// A bare remote `name` next to the repository.
    pub fn remote(&mut self, name: &str) -> &mut Self {
        let n = NEXT_REPO.fetch_add(1, Ordering::SeqCst);
        let remote = self.env.root().join(format!("remote-{n}.git"));
        std::fs::create_dir_all(&remote).expect("remote directory");
        self.env.run_ok(&remote, &["init", "-q", "--bare"]);
        let url = remote.to_string_lossy().into_owned();
        self.git(&["remote", "add", name, &url]);
        self.remotes.insert(name.to_owned(), remote);
        self
    }

    pub fn tag(&mut self, name: &str, at: &str, message: &str) -> &mut Self {
        let oid = self.oid(at);
        self.git(&["tag", "-a", name, "-m", message, &oid]);
        self
    }

    /// Holds `index.lock` (another git process seems to be running).
    pub fn lock(&mut self) -> &mut Self {
        std::fs::write(self.git_dir().join("index.lock"), b"").expect("index.lock");
        self
    }

    pub fn hook(&mut self, name: &str, script: &str) -> &mut Self {
        let dir = self.git_dir().join("hooks");
        std::fs::create_dir_all(&dir).expect("hooks directory");
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).expect("hook");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("hook mode");
        }
        self
    }

    /// A deterministic file of `size` bytes (not staged).
    pub fn large_file(&mut self, rel: &str, size: usize) -> &mut Self {
        let content: Vec<u8> = (0..size)
            .map(|i| u8::try_from(i % 251).unwrap_or(0))
            .collect();
        self.write(rel, content);
        self
    }

    pub fn info(&self, id: &str) -> RepositoryInfo {
        let git_dir = self.git_dir().to_string_lossy().into_owned();
        RepositoryInfo {
            id: RepoId::parse(id).expect("repo id"),
            worktree: Some(RepoPath::parse(&self.path.to_string_lossy()).expect("worktree")),
            git_dir: RepoPath::parse(&git_dir).expect("git dir"),
            common_dir: RepoPath::parse(&git_dir).expect("common dir"),
            is_bare: false,
            is_shallow: false,
            object_format: self.object_format,
        }
    }
}
