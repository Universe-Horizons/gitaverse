//! Fake process spawners (port of `@gitaverse/testing` `FakeProcessSpawner`,
//! `ControllableProcessSpawner` and `FakeChild`).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures_lite::future::poll_fn;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, Release, Result, TimerSource,
};
use gitaverse_ports::{
    ChildControl, ChildProcessHandle, KillMode, ProcessExit, ProcessSpawnerPort, ProcessSpec,
    ProcessStdin,
};

use super::clock::FakeClock;
use crate::exec::lock;

fn kill_signal(mode: KillMode) -> &'static str {
    match mode {
        KillMode::Graceful => "SIGTERM",
        KillMode::Tree => "SIGKILL",
    }
}

type Hook = Box<dyn FnOnce() + Send>;

struct ChildState {
    stdout: Option<Sender<Vec<u8>>>,
    stderr: Option<Sender<Vec<u8>>>,
    stdin: Vec<u8>,
    stdin_closed: bool,
    exited: Option<ProcessExit>,
    kill_mode: Option<KillMode>,
    exit_wakers: Vec<Waker>,
    on_stdin_close: Option<Hook>,
    keep: Vec<Release>,
}

/// The shared state of a fake child.
pub(crate) struct FakeChild {
    spec: ProcessSpec,
    exit_on_kill: bool,
    state: Mutex<ChildState>,
}

struct Control(Arc<FakeChild>);

impl ChildControl for Control {
    fn write_stdin<'a>(&'a self, data: &'a [u8]) -> BoxFuture<'a, ()> {
        {
            let mut state = lock(&self.0.state);
            // Like a closed pipe: writes after close (or after exit) are dropped.
            if !state.stdin_closed && state.exited.is_none() {
                state.stdin.extend_from_slice(data);
            }
        }
        Box::pin(std::future::ready(()))
    }

    fn close_stdin(&self) {
        self.0.close_stdin();
    }

    fn kill(&self, mode: KillMode) {
        self.0.kill(mode);
    }
}

impl FakeChild {
    fn spawn(
        pid: u32,
        spec: &ProcessSpec,
        opts: &CallOptions,
        exit_on_kill: bool,
    ) -> (Arc<Self>, ChildProcessHandle) {
        let (out_tx, out_rx): (Sender<Vec<u8>>, Receiver<Vec<u8>>) = async_channel::unbounded();
        let (err_tx, err_rx): (Sender<Vec<u8>>, Receiver<Vec<u8>>) = async_channel::unbounded();
        let mut stdin = Vec::new();
        let stdin_closed = match &spec.stdin {
            ProcessStdin::Pipe => false,
            ProcessStdin::Bytes(bytes) => {
                stdin.extend_from_slice(bytes);
                true
            }
            ProcessStdin::Ignore => true,
        };
        let child = Arc::new(Self {
            spec: spec.clone(),
            exit_on_kill,
            state: Mutex::new(ChildState {
                stdout: Some(out_tx),
                stderr: Some(err_tx),
                stdin,
                stdin_closed,
                exited: None,
                kill_mode: None,
                exit_wakers: Vec::new(),
                on_stdin_close: None,
                keep: Vec::new(),
            }),
        });
        // Port contract: a cancelled token kills the child ('tree'); the caller still observes
        // the exit.
        let weak = Arc::downgrade(&child);
        let registration = opts.cancel.on_cancel(move |_| {
            if let Some(child) = weak.upgrade() {
                child.kill(KillMode::Tree);
            }
        });
        child.keep(registration);
        let exit_child = Arc::clone(&child);
        let exit = poll_fn(move |cx| {
            let mut state = lock(&exit_child.state);
            if let Some(exit) = &state.exited {
                return Poll::Ready(exit.clone());
            }
            state.exit_wakers.push(cx.waker().clone());
            Poll::Pending
        });
        let handle = ChildProcessHandle {
            pid: Some(pid),
            stdout: Box::pin(out_rx),
            stderr: Box::pin(err_rx),
            exit: Box::pin(exit),
            control: Arc::new(Control(Arc::clone(&child))),
        };
        (child, handle)
    }

    fn keep(&self, release: Release) {
        let mut state = lock(&self.state);
        if state.exited.is_none() {
            state.keep.push(release);
            return;
        }
        drop(state);
        drop(release);
    }

    fn push_stdout(&self, bytes: &[u8]) {
        if let Some(tx) = &lock(&self.state).stdout {
            let _ = tx.try_send(bytes.to_vec());
        }
    }

    fn push_stderr(&self, bytes: &[u8]) {
        if let Some(tx) = &lock(&self.state).stderr {
            let _ = tx.try_send(bytes.to_vec());
        }
    }

    fn end_output(&self) {
        let mut state = lock(&self.state);
        state.stdout = None;
        state.stderr = None;
    }

    fn close_stdin(&self) {
        let hook = {
            let mut state = lock(&self.state);
            state.stdin_closed = true;
            state.on_stdin_close.take()
        };
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Records the first kill; a kill after the process ended is ignored.
    fn kill(&self, mode: KillMode) {
        {
            let mut state = lock(&self.state);
            if state.exited.is_some() {
                return;
            }
            if state.kill_mode.is_none() {
                state.kill_mode = Some(mode);
            }
        }
        if self.exit_on_kill {
            self.finish(ProcessExit {
                code: None,
                signal: Some(kill_signal(mode).to_owned()),
            });
        }
    }

    /// Ends the process: closes the pipes and settles `exit`. Later calls are ignored.
    fn finish(&self, status: ProcessExit) {
        let (wakers, keep, hook) = {
            let mut state = lock(&self.state);
            if state.exited.is_some() {
                return;
            }
            state.exited = Some(status);
            state.stdin_closed = true;
            state.stdout = None;
            state.stderr = None;
            (
                std::mem::take(&mut state.exit_wakers),
                std::mem::take(&mut state.keep),
                state.on_stdin_close.take(),
            )
        };
        drop(keep);
        drop(hook);
        for waker in wakers {
            waker.wake();
        }
    }

    fn exited(&self) -> Option<ProcessExit> {
        lock(&self.state).exited.clone()
    }
}

/// A spawned process under manual control.
#[derive(Clone)]
pub(crate) struct Controllable(Arc<FakeChild>);

impl Controllable {
    pub(crate) fn spec(&self) -> &ProcessSpec {
        &self.0.spec
    }

    pub(crate) fn emit_stdout(&self, b: impl AsRef<[u8]>) {
        self.0.push_stdout(b.as_ref());
    }

    pub(crate) fn emit_stderr(&self, b: impl AsRef<[u8]>) {
        self.0.push_stderr(b.as_ref());
    }

    pub(crate) fn exit(&self, code: i32) {
        self.0.finish(ProcessExit {
            code: Some(code),
            signal: None,
        });
    }

    pub(crate) fn exit_with_signal(&self, signal: &str) {
        self.0.finish(ProcessExit {
            code: None,
            signal: Some(signal.to_owned()),
        });
    }

    pub(crate) fn kill_mode(&self) -> Option<KillMode> {
        lock(&self.0.state).kill_mode
    }

    pub(crate) fn stdin(&self) -> Vec<u8> {
        lock(&self.0.state).stdin.clone()
    }

    pub(crate) fn stdin_text(&self) -> String {
        String::from_utf8_lossy(&self.stdin()).into_owned()
    }

    pub(crate) fn stdin_closed(&self) -> bool {
        lock(&self.0.state).stdin_closed
    }
}

#[derive(Default)]
struct CtlState {
    processes: Vec<Controllable>,
    unclaimed: VecDeque<Controllable>,
    failures: VecDeque<AppError>,
    pid: u32,
}

/// Every spawn succeeds and yields a [`Controllable`]; nothing happens until the test emits
/// output and exits it.
#[derive(Clone, Default)]
pub(crate) struct ControllableProcessSpawner {
    state: Arc<Mutex<CtlState>>,
    exit_on_kill: bool,
}

impl ControllableProcessSpawner {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Exits automatically (with the kill's signal) when killed.
    pub(crate) fn exiting_on_kill() -> Self {
        Self {
            state: Arc::default(),
            exit_on_kill: true,
        }
    }

    pub(crate) fn processes(&self) -> Vec<Controllable> {
        lock(&self.state).processes.clone()
    }

    /// The next process not yet returned by `next` (after the test let spawns happen).
    pub(crate) fn next(&self) -> Controllable {
        lock(&self.state)
            .unclaimed
            .pop_front()
            .expect("no unclaimed process was spawned")
    }
}

fn cancelled_error(opts: &CallOptions) -> Option<AppError> {
    opts.cancel.reason()
}

impl ProcessSpawnerPort for ControllableProcessSpawner {
    fn spawn(&self, spec: &ProcessSpec, opts: &CallOptions) -> Result<ChildProcessHandle> {
        if let Some(e) = cancelled_error(opts) {
            return Err(e);
        }
        let mut state = lock(&self.state);
        if let Some(e) = state.failures.pop_front() {
            return Err(e);
        }
        state.pid += 1;
        let (child, handle) = FakeChild::spawn(2000 + state.pid, spec, opts, self.exit_on_kill);
        let p = Controllable(child);
        state.processes.push(p.clone());
        state.unclaimed.push_back(p);
        Ok(handle)
    }
}

/// Which processes a scripted response applies to.
#[derive(Clone)]
enum Matcher {
    /// Tokens that must occur as a contiguous run of `args`.
    Tokens(Vec<String>),
    /// Exact `args` of one executable.
    Exact {
        executable: String,
        args: Vec<String>,
    },
}

impl Matcher {
    fn matches(&self, spec: &ProcessSpec) -> bool {
        match self {
            Self::Tokens(tokens) => {
                tokens.is_empty()
                    || spec
                        .args
                        .windows(tokens.len())
                        .any(|w| w.iter().zip(tokens).all(|(a, t)| a == t))
            }
            Self::Exact { executable, args } => {
                spec.executable.to_string_lossy() == executable.as_str() && &spec.args == args
            }
        }
    }
}

#[derive(Clone)]
struct Response {
    matcher: Matcher,
    out: Vec<Vec<u8>>,
    err: Vec<Vec<u8>>,
    status: ProcessExit,
    delay: Duration,
    hangs: bool,
    waits_for_stdin: bool,
    error: Option<AppError>,
    limit: Option<usize>,
    used: usize,
}

/// A spawn the fake saw.
#[derive(Clone)]
pub(crate) struct RecordedSpawn {
    pub(crate) spec: ProcessSpec,
    child: Option<Arc<FakeChild>>,
}

impl RecordedSpawn {
    pub(crate) fn stdin(&self) -> Vec<u8> {
        match &self.child {
            Some(child) => lock(&child.state).stdin.clone(),
            None => match &self.spec.stdin {
                ProcessStdin::Bytes(b) => b.clone(),
                ProcessStdin::Pipe | ProcessStdin::Ignore => Vec::new(),
            },
        }
    }

    pub(crate) fn killed(&self) -> Option<KillMode> {
        self.child.as_ref().and_then(|c| lock(&c.state).kill_mode)
    }
}

#[derive(Default)]
struct SpawnerState {
    responses: Vec<Response>,
    calls: Vec<RecordedSpawn>,
    unmatched: Vec<ProcessSpec>,
    pid: u32,
}

/// Spawner whose processes follow scripts registered with [`FakeProcessSpawner::on`]. The first
/// registered response (in registration order) that matches and is not used up serves the
/// spawn. A spawn nothing matches returns `Err(Internal)`.
#[derive(Clone, Default)]
pub(crate) struct FakeProcessSpawner {
    state: Arc<Mutex<SpawnerState>>,
    clock: Option<FakeClock>,
}

/// Fluent description of what a matched process does.
pub(crate) struct ScriptedResponse {
    state: Arc<Mutex<SpawnerState>>,
    index: usize,
}

impl ScriptedResponse {
    fn edit(self, f: impl FnOnce(&mut Response)) -> Self {
        if let Some(r) = lock(&self.state).responses.get_mut(self.index) {
            f(r);
        }
        self
    }

    pub(crate) fn stdout(self, data: impl AsRef<[u8]>) -> Self {
        let bytes = data.as_ref().to_vec();
        self.edit(|r| r.out.push(bytes))
    }

    pub(crate) fn stdout_chunks(self, chunks: &[&str]) -> Self {
        let chunks: Vec<Vec<u8>> = chunks.iter().map(|c| c.as_bytes().to_vec()).collect();
        self.edit(|r| r.out.extend(chunks))
    }

    pub(crate) fn stderr(self, data: impl AsRef<[u8]>) -> Self {
        let bytes = data.as_ref().to_vec();
        self.edit(|r| r.err.push(bytes))
    }

    pub(crate) fn exit(self, code: i32) -> Self {
        self.edit(|r| {
            r.status = ProcessExit {
                code: Some(code),
                signal: None,
            };
        })
    }

    pub(crate) fn signal(self, name: &str) -> Self {
        let name = name.to_owned();
        self.edit(|r| {
            r.status = ProcessExit {
                code: None,
                signal: Some(name),
            };
        })
    }

    pub(crate) fn delay(self, ms: u64) -> Self {
        self.edit(|r| r.delay = Duration::from_millis(ms))
    }

    pub(crate) fn hang(self) -> Self {
        self.edit(|r| r.hangs = true)
    }

    pub(crate) fn await_stdin_close(self) -> Self {
        self.edit(|r| r.waits_for_stdin = true)
    }

    pub(crate) fn spawn_error(self, error: AppError) -> Self {
        self.edit(|r| r.error = Some(error))
    }

    pub(crate) fn times(self, n: usize) -> Self {
        self.edit(|r| r.limit = Some(n))
    }
}

/// An error with `code` (the `ErrorLike` shorthand of the TypeScript fakes).
pub(crate) fn fake_error(code: ErrorCode) -> AppError {
    AppError::new(code, Message::new("test.fake", "fake error"))
}

impl FakeProcessSpawner {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Delays (`delay()`) use `clock`.
    pub(crate) fn with_clock(clock: &FakeClock) -> Self {
        Self {
            state: Arc::default(),
            clock: Some(clock.clone()),
        }
    }

    fn add(&self, matcher: Matcher) -> ScriptedResponse {
        let mut state = lock(&self.state);
        state.responses.push(Response {
            matcher,
            out: Vec::new(),
            err: Vec::new(),
            status: ProcessExit {
                code: Some(0),
                signal: None,
            },
            delay: Duration::ZERO,
            hangs: false,
            waits_for_stdin: false,
            error: None,
            limit: Some(1),
            used: 0,
        });
        ScriptedResponse {
            state: Arc::clone(&self.state),
            index: state.responses.len() - 1,
        }
    }

    /// Processes whose args contain `tokens` contiguously.
    pub(crate) fn on(&self, tokens: &[&str]) -> ScriptedResponse {
        self.add(Matcher::Tokens(
            tokens.iter().map(|t| (*t).to_owned()).collect(),
        ))
    }

    /// Processes running exactly `executable args`.
    pub(crate) fn on_exact(&self, executable: &str, args: &[&str]) -> ScriptedResponse {
        self.add(Matcher::Exact {
            executable: executable.to_owned(),
            args: args.iter().map(|t| (*t).to_owned()).collect(),
        })
    }

    pub(crate) fn calls(&self) -> Vec<RecordedSpawn> {
        lock(&self.state).calls.clone()
    }

    /// Panics when a spawn matched nothing or a response was not used as often as scripted.
    pub(crate) fn verify_all_consumed(&self) {
        let state = lock(&self.state);
        assert!(state.unmatched.is_empty(), "unexpected spawns");
        for (i, r) in state.responses.iter().enumerate() {
            assert!(
                r.used >= r.limit.unwrap_or(1),
                "response #{i} used {} time(s)",
                r.used
            );
        }
    }

    fn play_now(response: &Response, child: &FakeChild) {
        if child.exited().is_some() {
            return;
        }
        for chunk in &response.out {
            child.push_stdout(chunk);
        }
        for chunk in &response.err {
            child.push_stderr(chunk);
        }
        if response.hangs {
            child.end_output();
            return;
        }
        child.finish(response.status.clone());
    }

    fn play(&self, response: Response, child: &Arc<FakeChild>) {
        let delay = response.delay;
        let target = Arc::downgrade(child);
        let start = move || {
            let Some(child) = target.upgrade() else {
                return;
            };
            let closed = lock(&child.state).stdin_closed;
            if response.waits_for_stdin && !closed {
                let weak = Arc::downgrade(&child);
                lock(&child.state).on_stdin_close = Some(Box::new(move || {
                    if let Some(child) = weak.upgrade() {
                        Self::play_now(&response, &child);
                    }
                }));
            } else {
                Self::play_now(&response, &child);
            }
        };
        match &self.clock {
            Some(clock) if !delay.is_zero() => {
                let timer = clock.set_timeout(delay, Box::new(start));
                child.keep(timer);
            }
            _ => start(),
        }
    }
}

impl ProcessSpawnerPort for FakeProcessSpawner {
    fn spawn(&self, spec: &ProcessSpec, opts: &CallOptions) -> Result<ChildProcessHandle> {
        let record = |child: Option<Arc<FakeChild>>, _failed: bool| RecordedSpawn {
            spec: spec.clone(),
            child,
        };
        if let Some(e) = cancelled_error(opts) {
            lock(&self.state).calls.push(record(None, true));
            return Err(e);
        }
        let (response, pid) = {
            let mut state = lock(&self.state);
            let found = state
                .responses
                .iter_mut()
                .find(|r| r.limit.is_none_or(|l| r.used < l) && r.matcher.matches(spec));
            let Some(response) = found else {
                state.unmatched.push(spec.clone());
                state.calls.push(record(None, true));
                return Err(AppError::new(
                    ErrorCode::Internal,
                    Message::new(
                        "test.spawn.unexpected",
                        "FakeProcessSpawner: no scripted response matches this process.",
                    ),
                ));
            };
            response.used += 1;
            let response = response.clone();
            if let Some(e) = &response.error {
                state.calls.push(record(None, true));
                return Err(e.clone());
            }
            state.pid += 1;
            (response, 1000 + state.pid)
        };
        let (child, handle) = FakeChild::spawn(pid, spec, opts, true);
        lock(&self.state)
            .calls
            .push(record(Some(Arc::clone(&child)), false));
        self.play(response, &child);
        Ok(handle)
    }
}
