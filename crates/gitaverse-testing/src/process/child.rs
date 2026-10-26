//! The child-process handle shared by both fake spawners (port of `process/fake-child.ts`).

use std::sync::{Arc, Mutex};

use async_channel::Sender;
use gitaverse_kernel::{BoxFuture, CallOptions, Release};
use gitaverse_ports::{
    ChildControl, ChildProcessHandle, KillMode, ProcessExit, ProcessSpec, ProcessStdin,
};

use crate::internal::latch::Latch;
use crate::internal::lock;

/// The signal a fake reports for each kill mode (what Node reports on POSIX).
pub fn kill_signal(mode: KillMode) -> &'static str {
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
    kill_mode: Option<KillMode>,
    on_stdin_close: Option<Hook>,
    /// Registrations (abort listener, delay timer) released when the process ends.
    keep: Vec<Release>,
}

/// A fake child: two byte channels, captured stdin and an exit latch. Exiting closes stdout,
/// stderr and stdin; a kill is recorded and, when `exit_on_kill`, ends the process with the
/// kill's signal.
pub(crate) struct FakeChild {
    pub(crate) pid: u32,
    pub(crate) spec: ProcessSpec,
    exit_on_kill: bool,
    exit: Arc<Latch<ProcessExit>>,
    killed: Arc<Latch<KillMode>>,
    stdin_closed: Arc<Latch<()>>,
    state: Mutex<ChildState>,
}

struct Control(Arc<FakeChild>);

impl ChildControl for Control {
    fn write_stdin<'a>(&'a self, data: &'a [u8]) -> BoxFuture<'a, ()> {
        {
            let mut state = lock(&self.0.state);
            // Like a closed pipe: writes after close (or after exit) are dropped and still
            // resolve.
            if !state.stdin_closed && self.0.exit.get().is_none() {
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
    /// Starts a fake child; a cancelled `opts.cancel` later kills it (`Tree`).
    pub(crate) fn spawn(
        pid: u32,
        spec: &ProcessSpec,
        opts: &CallOptions,
        exit_on_kill: bool,
    ) -> (Arc<Self>, ChildProcessHandle) {
        let (out_tx, out_rx) = async_channel::unbounded::<Vec<u8>>();
        let (err_tx, err_rx) = async_channel::unbounded::<Vec<u8>>();
        let (stdin, stdin_closed) = match &spec.stdin {
            ProcessStdin::Pipe => (Vec::new(), false),
            ProcessStdin::Bytes(bytes) => (bytes.clone(), true),
            ProcessStdin::Ignore => (Vec::new(), true),
        };
        let closed = Latch::new();
        if stdin_closed {
            closed.set(());
        }
        let child = Arc::new(Self {
            pid,
            spec: spec.clone(),
            exit_on_kill,
            exit: Latch::new(),
            killed: Latch::new(),
            stdin_closed: closed,
            state: Mutex::new(ChildState {
                stdout: Some(out_tx),
                stderr: Some(err_tx),
                stdin,
                stdin_closed,
                kill_mode: None,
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
        let handle = ChildProcessHandle {
            pid: Some(pid),
            stdout: Box::pin(out_rx),
            stderr: Box::pin(err_rx),
            exit: Box::pin(child.exit.wait()),
            control: Arc::new(Control(Arc::clone(&child))),
        };
        (child, handle)
    }

    /// Keeps `release` until the process ends (released at once when it already has).
    pub(crate) fn keep(&self, release: Release) {
        if self.exit.get().is_some() {
            drop(release);
            return;
        }
        lock(&self.state).keep.push(release);
    }

    pub(crate) fn push_stdout(&self, bytes: &[u8]) {
        if let Some(tx) = &lock(&self.state).stdout {
            let _ = tx.try_send(bytes.to_vec());
        }
    }

    pub(crate) fn push_stderr(&self, bytes: &[u8]) {
        if let Some(tx) = &lock(&self.state).stderr {
            let _ = tx.try_send(bytes.to_vec());
        }
    }

    /// Closes stdout and stderr without exiting.
    pub(crate) fn end_output(&self) {
        let mut state = lock(&self.state);
        state.stdout = None;
        state.stderr = None;
    }

    pub(crate) fn close_stdin(&self) {
        let hook = {
            let mut state = lock(&self.state);
            state.stdin_closed = true;
            state.on_stdin_close.take()
        };
        self.stdin_closed.set(());
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Runs `hook` once stdin is closed (now, when it already is).
    pub(crate) fn when_stdin_closed(&self, hook: Hook) {
        let mut state = lock(&self.state);
        if !state.stdin_closed {
            state.on_stdin_close = Some(hook);
            return;
        }
        drop(state);
        hook();
    }

    /// Records the first kill; a kill after the process ended is ignored, as with a real
    /// process.
    pub(crate) fn kill(&self, mode: KillMode) {
        if self.exit.get().is_some() {
            return;
        }
        {
            let mut state = lock(&self.state);
            if state.kill_mode.is_none() {
                state.kill_mode = Some(mode);
            }
        }
        self.killed.set(mode);
        if self.exit_on_kill {
            self.finish(ProcessExit {
                code: None,
                signal: Some(kill_signal(mode).to_owned()),
            });
        }
    }

    /// Ends the process: closes the pipes and settles `exit`. Later calls are ignored.
    pub(crate) fn finish(&self, status: ProcessExit) {
        if self.exit.get().is_some() {
            return;
        }
        let (keep, hook) = {
            let mut state = lock(&self.state);
            state.stdin_closed = true;
            state.stdout = None;
            state.stderr = None;
            (std::mem::take(&mut state.keep), state.on_stdin_close.take())
        };
        self.stdin_closed.set(());
        self.exit.set(status);
        drop(keep);
        drop(hook);
    }

    pub(crate) fn exited(&self) -> Option<ProcessExit> {
        self.exit.get()
    }

    pub(crate) fn kill_mode(&self) -> Option<KillMode> {
        lock(&self.state).kill_mode
    }

    pub(crate) fn stdin(&self) -> Vec<u8> {
        lock(&self.state).stdin.clone()
    }

    pub(crate) fn stdin_is_closed(&self) -> bool {
        lock(&self.state).stdin_closed
    }

    pub(crate) fn killed_latch(&self) -> &Arc<Latch<KillMode>> {
        &self.killed
    }
}
