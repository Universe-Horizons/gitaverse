//! [`ProcessSpawnerPort`] whose processes a test drives by hand: races, cancellation (port of
//! `process/controllable-process-spawner.ts`).

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex};

use async_channel::Sender;
use gitaverse_kernel::{AppError, CallOptions, Result};
use gitaverse_ports::{ChildProcessHandle, KillMode, ProcessExit, ProcessSpawnerPort, ProcessSpec};

use super::child::FakeChild;
use crate::fault::ErrorLike;
use crate::internal::lock;

/// A spawned process under manual control (cheap to clone; clones share the process).
#[derive(Clone)]
pub struct ControllableProcess {
    child: Arc<FakeChild>,
}

impl std::fmt::Debug for ControllableProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControllableProcess")
            .field("pid", &self.child.pid)
            .field("args", &self.child.spec.args)
            .field("exited", &self.child.exited())
            .finish()
    }
}

impl PartialEq for ControllableProcess {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.child, &other.child)
    }
}

impl ControllableProcess {
    /// The spec it was spawned with.
    pub fn spec(&self) -> &ProcessSpec {
        &self.child.spec
    }

    /// Its fake pid (also in the handle the code under test received).
    pub fn pid(&self) -> u32 {
        self.child.pid
    }

    /// Delivers stdout bytes. Ignored after the output ended.
    pub fn emit_stdout(&self, bytes: impl AsRef<[u8]>) {
        self.child.push_stdout(bytes.as_ref());
    }

    /// Delivers stderr bytes. Ignored after the output ended.
    pub fn emit_stderr(&self, bytes: impl AsRef<[u8]>) {
        self.child.push_stderr(bytes.as_ref());
    }

    /// Closes stdout and stderr without exiting (output ends before the exit status
    /// arrives).
    pub fn end_output(&self) {
        self.child.end_output();
    }

    /// Exits with `code`, closing every pipe. Only the first exit counts.
    pub fn exit(&self, code: i32) {
        self.child.finish(ProcessExit {
            code: Some(code),
            signal: None,
        });
    }

    /// Exits by a signal (`code` is `None`).
    pub fn exit_with_signal(&self, signal: &str) {
        self.child.finish(ProcessExit {
            code: None,
            signal: Some(signal.to_owned()),
        });
    }

    /// Resolves with the first kill request's mode (a cancelled spawn token counts as
    /// `Tree`).
    pub fn killed(&self) -> impl Future<Output = KillMode> + Send + 'static + use<> {
        self.child.killed_latch().wait()
    }

    /// The first kill mode requested, `None` while not killed.
    pub fn kill_mode(&self) -> Option<KillMode> {
        self.child.kill_mode()
    }

    /// Everything written to stdin so far.
    pub fn stdin(&self) -> Vec<u8> {
        self.child.stdin()
    }

    /// Stdin is closed.
    pub fn stdin_closed(&self) -> bool {
        self.child.stdin_is_closed()
    }

    /// Exit status once ended.
    pub fn exited(&self) -> Option<ProcessExit> {
        self.child.exited()
    }
}

#[derive(Default)]
struct State {
    processes: Vec<ControllableProcess>,
    unclaimed: VecDeque<ControllableProcess>,
    waiters: VecDeque<Sender<ControllableProcess>>,
    failures: VecDeque<AppError>,
    next_pid: u32,
}

/// Every spawn succeeds and yields a [`ControllableProcess`]; nothing happens until the test
/// emits output and exits it. [`next`](Self::next) hands out processes in spawn order, waiting
/// for the next spawn when none is pending.
#[derive(Clone, Default)]
pub struct ControllableProcessSpawner {
    state: Arc<Mutex<State>>,
    exit_on_kill: bool,
}

impl std::fmt::Debug for ControllableProcessSpawner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControllableProcessSpawner")
            .field("processes", &lock(&self.state).processes.len())
            .field("exit_on_kill", &self.exit_on_kill)
            .finish()
    }
}

impl ControllableProcessSpawner {
    /// A spawner whose processes exit only when the test says so.
    pub fn new() -> Self {
        Self::default()
    }

    /// A spawner whose processes exit automatically (with the kill's signal) when killed (TS
    /// `{ exitOnKill: true }`).
    pub fn exiting_on_kill() -> Self {
        Self {
            state: Arc::default(),
            exit_on_kill: true,
        }
    }

    /// Every process spawned so far, in spawn order.
    pub fn processes(&self) -> Vec<ControllableProcess> {
        lock(&self.state).processes.clone()
    }

    /// Processes that have not exited.
    pub fn running(&self) -> Vec<ControllableProcess> {
        lock(&self.state)
            .processes
            .iter()
            .filter(|p| p.exited().is_none())
            .cloned()
            .collect()
    }

    /// The next process not yet handed out, if one was spawned.
    pub fn try_next(&self) -> Option<ControllableProcess> {
        lock(&self.state).unclaimed.pop_front()
    }

    /// The next process not yet handed out, waiting for a spawn if needed.
    pub fn next(&self) -> impl Future<Output = ControllableProcess> + Send + 'static + use<> {
        let receiver = {
            let mut state = lock(&self.state);
            if let Some(p) = state.unclaimed.pop_front() {
                Err(p)
            } else {
                let (tx, rx) = async_channel::bounded(1);
                state.waiters.push_back(tx);
                Ok(rx)
            }
        };
        async move {
            match receiver {
                Err(ready) => ready,
                Ok(rx) => rx
                    .recv()
                    .await
                    .expect("the spawner outlives its next() futures"),
            }
        }
    }

    /// Makes the next spawn fail with `error` (e.g. `NotFound`).
    pub fn fail_next_spawn(&self, error: impl Into<ErrorLike>) {
        let error = error.into().into_error("spawn");
        lock(&self.state).failures.push_back(error);
    }
}

impl ProcessSpawnerPort for ControllableProcessSpawner {
    fn spawn(&self, spec: &ProcessSpec, opts: &CallOptions) -> Result<ChildProcessHandle> {
        opts.cancel.check()?;
        let mut state = lock(&self.state);
        if let Some(error) = state.failures.pop_front() {
            return Err(error);
        }
        state.next_pid += 1;
        let pid = 2000 + state.next_pid;
        let (child, handle) = FakeChild::spawn(pid, spec, opts, self.exit_on_kill);
        let process = ControllableProcess { child };
        state.processes.push(process.clone());
        let mut process = Some(process);
        while let Some(waiter) = state.waiters.pop_front() {
            if let Some(p) = process.take() {
                match waiter.try_send(p) {
                    Ok(()) => break,
                    // A dropped `next()` future: hand the process to the next waiter.
                    Err(e) => process = Some(e.into_inner()),
                }
            }
        }
        if let Some(p) = process {
            state.unclaimed.push_back(p);
        }
        Ok(handle)
    }
}
