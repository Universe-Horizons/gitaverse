//! Scripted [`ProcessSpawnerPort`]: canned output per argv pattern, every spawn recorded (port
//! of `process/fake-process-spawner.ts`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result, TimerSource};
use gitaverse_ports::{
    ChildProcessHandle, KillMode, ProcessExit, ProcessSpawnerPort, ProcessSpec, ProcessStdin,
};

use super::argv::{ArgvMatcher, describe_matcher, describe_spec, matches_spec};
use super::child::FakeChild;
use crate::fault::ErrorLike;
use crate::internal::lock;

#[derive(Clone)]
struct Response {
    matcher: ArgvMatcher,
    index: usize,
    out: Vec<Vec<u8>>,
    err: Vec<Vec<u8>>,
    status: ProcessExit,
    delay: Duration,
    hangs: bool,
    waits_for_stdin: bool,
    error: Option<AppError>,
    /// `None`: any number of spawns (`persist`).
    limit: Option<usize>,
    used: usize,
}

impl Response {
    fn available(&self) -> bool {
        self.limit.is_none_or(|l| self.used < l)
    }
}

/// A spawn the fake saw, with live views of what happened to the process afterwards.
#[derive(Clone)]
pub struct RecordedSpawn {
    /// The spec as given.
    pub spec: ProcessSpec,
    /// Index (registration order) of the response that served it; `None` when none matched
    /// (TS `-1`).
    pub response_index: Option<usize>,
    /// The spawn returned `Err` (scripted `spawn_error`, unmatched argv or a cancelled token).
    pub failed: bool,
    child: Option<Arc<FakeChild>>,
}

impl std::fmt::Debug for RecordedSpawn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordedSpawn")
            .field("args", &self.spec.args)
            .field("response_index", &self.response_index)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

impl RecordedSpawn {
    /// `spec.args`.
    pub fn args(&self) -> &[String] {
        &self.spec.args
    }

    /// Stdin bytes received so far (spec bytes plus `write_stdin` data).
    pub fn stdin(&self) -> Vec<u8> {
        match (&self.child, &self.spec.stdin) {
            (Some(child), _) => child.stdin(),
            (None, ProcessStdin::Bytes(b)) => b.clone(),
            (None, ProcessStdin::Pipe | ProcessStdin::Ignore) => Vec::new(),
        }
    }

    /// Stdin is closed (always true for a failed spawn).
    pub fn stdin_closed(&self) -> bool {
        self.child.as_ref().is_none_or(|c| c.stdin_is_closed())
    }

    /// First kill mode requested, if any.
    pub fn killed(&self) -> Option<KillMode> {
        self.child.as_ref().and_then(|c| c.kill_mode())
    }

    /// Exit status once the process ended.
    pub fn exit(&self) -> Option<ProcessExit> {
        self.child.as_ref().and_then(|c| c.exited())
    }
}

#[derive(Default)]
struct State {
    responses: Vec<Response>,
    calls: Vec<RecordedSpawn>,
    unmatched: Vec<ProcessSpec>,
    next_pid: u32,
}

/// Fluent description of what a matched process does. Every method returns the response.
#[derive(Clone)]
pub struct ScriptedResponse {
    state: Arc<Mutex<State>>,
    index: usize,
}

impl std::fmt::Debug for ScriptedResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedResponse")
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

#[expect(
    clippy::return_self_not_must_use,
    reason = "fluent configuration of shared state: the returned handle is optional"
)]
impl ScriptedResponse {
    fn edit(self, f: impl FnOnce(&mut Response)) -> Self {
        if let Some(r) = lock(&self.state).responses.get_mut(self.index) {
            f(r);
        }
        self
    }

    /// Appends one stdout chunk.
    pub fn stdout(self, data: impl AsRef<[u8]>) -> Self {
        let bytes = data.as_ref().to_vec();
        self.edit(|r| r.out.push(bytes))
    }

    /// Appends one stdout chunk per element.
    pub fn stdout_chunks<C: AsRef<[u8]>>(self, chunks: impl IntoIterator<Item = C>) -> Self {
        let chunks: Vec<Vec<u8>> = chunks.into_iter().map(|c| c.as_ref().to_vec()).collect();
        self.edit(|r| r.out.extend(chunks))
    }

    /// Appends stderr output (one chunk).
    pub fn stderr(self, data: impl AsRef<[u8]>) -> Self {
        let bytes = data.as_ref().to_vec();
        self.edit(|r| r.err.push(bytes))
    }

    /// Exit code (default 0).
    pub fn exit(self, code: i32) -> Self {
        self.edit(|r| {
            r.status = ProcessExit {
                code: Some(code),
                signal: None,
            };
        })
    }

    /// Ends the process by a signal instead of an exit code (`code` is then `None`).
    pub fn signal(self, name: &str) -> Self {
        let name = name.to_owned();
        self.edit(|r| {
            r.status = ProcessExit {
                code: None,
                signal: Some(name),
            };
        })
    }

    /// Waits `delay` (on the spawner's clock, or in real time without one) before producing
    /// output and exiting.
    pub fn delay(self, delay: Duration) -> Self {
        self.edit(|r| r.delay = delay)
    }

    /// [`delay`](Self::delay) in milliseconds.
    pub fn delay_ms(self, ms: u64) -> Self {
        self.delay(Duration::from_millis(ms))
    }

    /// Produces the output but never exits on its own; a kill ends it with the kill's signal.
    pub fn hang(self) -> Self {
        self.edit(|r| r.hangs = true)
    }

    /// Waits for stdin to be closed before producing output (like `git apply` reading a
    /// patch).
    pub fn await_stdin_close(self) -> Self {
        self.edit(|r| r.waits_for_stdin = true)
    }

    /// `spawn` itself fails with this error (e.g. `NotFound` for a missing executable).
    pub fn spawn_error(self, error: impl Into<ErrorLike>) -> Self {
        let error = error.into().into_error("spawn");
        self.edit(|r| r.error = Some(error))
    }

    /// Serves exactly `n` spawns (default 1); panics for 0.
    pub fn times(self, n: usize) -> Self {
        assert!(n >= 1, "times(n) needs a positive integer");
        self.edit(|r| r.limit = Some(n))
    }

    /// Serves any number of spawns (`verify_all_consumed` then requires at least one).
    pub fn persist(self) -> Self {
        self.edit(|r| r.limit = None)
    }
}

/// Spawner whose processes follow scripts registered with [`on`](Self::on).
///
/// Precedence: the first registered response (in registration order) that matches and is not
/// used up serves the spawn, so `on(x).stdout("1"); on(x).stdout("2")` answers two spawns in
/// order, and a specific response must be registered before a broad `persist()` one.
///
/// A spawn nothing matches returns `Err(Internal)` (with the argv as the `command` detail) and
/// makes [`verify_all_consumed`](Self::verify_all_consumed) fail. An already cancelled token
/// returns its reason (`Cancelled`); a later cancellation kills the process (`Tree`), which
/// then exits with `SIGKILL`. Output is buffered, so it is delivered even when the consumer
/// starts reading after the process exited.
#[derive(Clone, Default)]
pub struct FakeProcessSpawner {
    state: Arc<Mutex<State>>,
    clock: Option<Arc<dyn TimerSource>>,
}

impl std::fmt::Debug for FakeProcessSpawner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = lock(&self.state);
        f.debug_struct("FakeProcessSpawner")
            .field("responses", &state.responses.len())
            .field("calls", &state.calls.len())
            .finish_non_exhaustive()
    }
}

impl FakeProcessSpawner {
    /// A spawner whose delays wait in real time.
    pub fn new() -> Self {
        Self::default()
    }

    /// A spawner whose delays wait on `clock` (TS `{ clock }`).
    pub fn with_clock(clock: Arc<dyn TimerSource>) -> Self {
        Self {
            state: Arc::default(),
            clock: Some(clock),
        }
    }

    /// Registers a response for processes matching `matcher`; configure it fluently.
    pub fn on(&self, matcher: impl Into<ArgvMatcher>) -> ScriptedResponse {
        let mut state = lock(&self.state);
        let index = state.responses.len();
        state.responses.push(Response {
            matcher: matcher.into(),
            index,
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
            index,
        }
    }

    /// Every spawn in order.
    pub fn calls(&self) -> Vec<RecordedSpawn> {
        lock(&self.state).calls.clone()
    }

    /// Argument lists of every spawn, for snapshot assertions.
    pub fn argvs(&self) -> Vec<Vec<String>> {
        lock(&self.state)
            .calls
            .iter()
            .map(|c| c.spec.args.clone())
            .collect()
    }

    /// The problems [`verify_all_consumed`](Self::verify_all_consumed) reports (empty when
    /// every expectation was met).
    pub fn consumption_problems(&self) -> Vec<String> {
        let state = lock(&self.state);
        let mut problems: Vec<String> = state
            .unmatched
            .iter()
            .map(|spec| format!("unexpected spawn: {}", describe_spec(spec)))
            .collect();
        for r in &state.responses {
            let expected = r.limit.unwrap_or(1);
            if r.used < expected {
                let wanted = r
                    .limit
                    .map_or_else(|| "at least 1".to_owned(), |l| l.to_string());
                problems.push(format!(
                    "response #{} {} used {} of {wanted} time(s)",
                    r.index,
                    describe_matcher(&r.matcher),
                    r.used
                ));
            }
        }
        problems
    }

    /// Panics when a spawn matched nothing, or a response was not used as often as scripted
    /// (`times(n)`: exactly n; `persist()`: at least once).
    pub fn verify_all_consumed(&self) {
        let problems = self.consumption_problems();
        assert!(
            problems.is_empty(),
            "FakeProcessSpawner::verify_all_consumed:\n  {}",
            problems.join("\n  ")
        );
    }

    fn record(
        &self,
        spec: &ProcessSpec,
        child: Option<Arc<FakeChild>>,
        index: Option<usize>,
        failed: bool,
    ) {
        lock(&self.state).calls.push(RecordedSpawn {
            spec: spec.clone(),
            response_index: index,
            failed,
            child,
        });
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
            if response.waits_for_stdin {
                let weak = Arc::downgrade(&child);
                child.when_stdin_closed(Box::new(move || {
                    if let Some(child) = weak.upgrade() {
                        Self::play_now(&response, &child);
                    }
                }));
            } else {
                Self::play_now(&response, &child);
            }
        };
        if delay.is_zero() {
            start();
            return;
        }
        match &self.clock {
            Some(clock) => {
                let timer = clock.set_timeout(delay, Box::new(start));
                child.keep(timer);
            }
            None => {
                std::thread::spawn(move || {
                    std::thread::sleep(delay);
                    start();
                });
            }
        }
    }
}

impl ProcessSpawnerPort for FakeProcessSpawner {
    fn spawn(&self, spec: &ProcessSpec, opts: &CallOptions) -> Result<ChildProcessHandle> {
        if let Err(reason) = opts.cancel.check() {
            self.record(spec, None, None, true);
            return Err(reason);
        }
        let found = {
            let mut state = lock(&self.state);
            let found = state
                .responses
                .iter_mut()
                .find(|r| r.available() && matches_spec(&r.matcher, spec));
            match found {
                None => None,
                Some(r) => {
                    r.used += 1;
                    let r = r.clone();
                    state.next_pid += 1;
                    Some((r, 1000 + state.next_pid))
                }
            }
        };
        let Some((response, pid)) = found else {
            lock(&self.state).unmatched.push(spec.clone());
            self.record(spec, None, None, true);
            let argv = std::iter::once(spec.executable.to_string_lossy().into_owned())
                .chain(spec.args.iter().cloned());
            return Err(AppError::new(
                ErrorCode::Internal,
                Message::new(
                    "testing.spawn.unexpected",
                    "FakeProcessSpawner: no scripted response matches this process.",
                ),
            )
            .with_command(argv));
        };
        if let Some(error) = &response.error {
            self.record(spec, None, Some(response.index), true);
            return Err(error.clone());
        }
        let (child, handle) = FakeChild::spawn(pid, spec, opts, true);
        self.record(spec, Some(Arc::clone(&child)), Some(response.index), false);
        self.play(response, &child);
        Ok(handle)
    }
}
