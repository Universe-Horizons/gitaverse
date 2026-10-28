//! The real backend: `portable-pty` (openpty on Unix, `ConPTY` on Windows), the replacement of
//! node-pty.
//!
//! Three blocking loops per session run on the `blocking` pool: the reader (pty output,
//! decoded incrementally), the writer (keyboard input, queued so `write` never blocks) and the
//! waiter (the child's exit). Like node-pty, the exit is reported once the output has ended,
//! or [`CLOSE_GRACE`] after the child exited when something else (a background job) keeps the
//! terminal open.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gitaverse_ports::PtySignal;
use portable_pty::{CommandBuilder, MasterPty, PtySize};

use crate::pty::{PtyBackend, PtyBackendProcess, PtyBackendSpawn, PtyEvents};
use crate::utf8::Utf8Stream;

/// How long the exit waits for the rest of the output after the child exited (node-pty's
/// `DESTROY_SOCKET_TIMEOUT_MS`).
const CLOSE_GRACE: Duration = Duration::from_millis(200);

/// Size of one read from the pty.
const READ_CHUNK: usize = 16 * 1024;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Converts a `portable-pty` error (an `anyhow::Error`) to an `io::Error`: the OS error when
/// the chain holds one, else the first line of the message (later lines may list `PATH`).
fn to_io(error: &(dyn std::error::Error + 'static)) -> io::Error {
    let mut level: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(e) = level {
        if let Some(io_error) = e.downcast_ref::<io::Error>() {
            return match io_error.raw_os_error() {
                Some(code) => io::Error::from_raw_os_error(code),
                None => io::Error::new(io_error.kind(), first_line(&io_error.to_string())),
            };
        }
        level = e.source();
    }
    io::Error::other(first_line(&error.to_string()))
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_owned()
}

/// The `portable-pty` backend.
#[derive(Debug, Default)]
pub(crate) struct NativePtyBackend;

impl PtyBackend for NativePtyBackend {
    fn spawn(
        &self,
        request: &PtyBackendSpawn<'_>,
        events: PtyEvents,
    ) -> io::Result<Box<dyn PtyBackendProcess>> {
        let system = portable_pty::native_pty_system();
        let pair = system
            .openpty(PtySize {
                rows: request.rows,
                cols: request.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| to_io(&*e))?;
        let reader = pair.master.try_clone_reader().map_err(|e| to_io(&*e))?;
        let writer = pair.master.take_writer().map_err(|e| to_io(&*e))?;
        let cmd = command(request.file, request.args, request.cwd, request.env);
        let child = pair.slave.spawn_command(cmd).map_err(|e| to_io(&*e))?;
        // Only the child keeps the terminal's slave side open, so the reader sees the end of
        // the output when the child (and whatever it started) is gone.
        drop(pair.slave);
        let pid = child.process_id().unwrap_or(0);
        let (child, killer) = ChildWait::new(child)?;
        let master = Arc::new(Mutex::new(Some(pair.master)));
        let (input, queued) = async_channel::unbounded::<String>();
        let (eof_tx, eof_rx) = mpsc::channel::<()>();

        let output_events = events.clone();
        let replies = input.clone();
        blocking::unblock(move || read_loop(reader, &output_events, &replies, &eof_tx)).detach();
        blocking::unblock(move || write_loop(writer, &queued)).detach();
        let closing_master = Arc::clone(&master);
        let closing_input = input.clone();
        blocking::unblock(move || {
            let exit = child.wait();
            // Closing the master ends `ConPTY`'s output pipe; on Unix the reader keeps its own
            // descriptor and drains what is left.
            drop(lock(&closing_master).take());
            closing_input.close();
            // Both a message and a dropped sender mean the output has ended.
            let _ = eof_rx.recv_timeout(CLOSE_GRACE);
            events.exit(exit);
        })
        .detach();

        Ok(Box::new(NativeProcess {
            pid,
            master,
            input,
            killer,
        }))
    }
}

fn command(
    file: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
) -> CommandBuilder {
    let mut cmd = CommandBuilder::new(file);
    cmd.args(args);
    // `CommandBuilder::new` starts from the host environment; the shell gets only `env`.
    cmd.env_clear();
    for (name, value) in env {
        cmd.env(name, value);
    }
    cmd.cwd(cwd);
    cmd
}

/// The cursor position request `ConPTY` sends when it starts.
const CURSOR_POSITION_REQUEST: &str = "\x1b[6n";

fn read_loop(
    mut reader: Box<dyn Read + Send>,
    events: &PtyEvents,
    replies: &async_channel::Sender<String>,
    eof: &mpsc::Sender<()>,
) {
    let mut buf = vec![0_u8; READ_CHUNK];
    let mut decoder = Utf8Stream::default();
    // portable-pty opens `ConPTY` with `PSEUDOCONSOLE_INHERIT_CURSOR`, so the console asks for the
    // cursor position first and starts the shell only once answered. node-pty (the TS adapter)
    // never asked, so the request is answered here and not passed on.
    let mut awaiting_cursor_request = cfg!(windows);
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let mut text = decoder.push(buf.get(..n).unwrap_or_default());
                if awaiting_cursor_request && let Some(at) = text.find(CURSOR_POSITION_REQUEST) {
                    awaiting_cursor_request = false;
                    text.replace_range(at..at + CURSOR_POSITION_REQUEST.len(), "");
                    let _ = replies.try_send("\x1b[1;1R".to_owned());
                }
                if !text.is_empty() {
                    events.data(&text);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // EIO on Linux once the slave side is closed: the end of the output.
            Err(_) => break,
        }
    }
    events.data(&decoder.finish());
    let _ = eof.send(());
}

fn write_loop(mut writer: Box<dyn Write + Send>, queued: &async_channel::Receiver<String>) {
    while let Ok(chunk) = queued.recv_blocking() {
        if writer
            .write_all(chunk.as_bytes())
            .and_then(|()| writer.flush())
            .is_err()
        {
            queued.close();
            break;
        }
    }
}

struct NativeProcess {
    pid: u32,
    master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    input: async_channel::Sender<String>,
    killer: Killer,
}

impl PtyBackendProcess for NativeProcess {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn write(&self, data: &str) -> io::Result<()> {
        self.input
            .try_send(data.to_owned())
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "the terminal input is closed"))
    }

    fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        match lock(&self.master).as_ref() {
            Some(master) => master
                .resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|e| to_io(&*e)),
            None => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the terminal is closed",
            )),
        }
    }

    fn kill(&self, signal: Option<PtySignal>) -> io::Result<()> {
        self.killer.kill(signal)
    }
}

#[cfg(unix)]
use unix::{ChildWait, Killer};
#[cfg(windows)]
use windows::{ChildWait, Killer};

#[cfg(unix)]
mod unix {
    //! Unix: the child is a `std::process::Child`. The waiter observes the exit without reaping
    //! (`waitid` with `WNOWAIT`), then reaps under the lock that `kill` takes, so a signal never
    //! reaches a reused pid.

    use std::io;
    use std::os::unix::process::ExitStatusExt;
    use std::sync::{Arc, Mutex};

    use gitaverse_ports::{PtyExit, PtySignal};
    use portable_pty::Child;
    use rustix::process::{Pid, Signal, WaitId, WaitIdOptions};

    use super::lock;

    struct State {
        child: std::process::Child,
        reaped: bool,
    }

    struct Shared {
        pid: Pid,
        state: Mutex<State>,
    }

    /// Waits for the child's exit (on the waiter thread).
    pub(super) struct ChildWait(Arc<Shared>);

    /// Signals the child until it has been reaped.
    pub(super) struct Killer(Arc<Shared>);

    impl ChildWait {
        pub(super) fn new(child: Box<dyn Child + Send + Sync>) -> io::Result<(Self, Killer)> {
            let child: Box<dyn Child> = child;
            let child = match child.downcast::<std::process::Child>() {
                Ok(child) => *child,
                Err(mut other) => {
                    let _ = other.kill();
                    return Err(io::Error::other("unexpected pty child type"));
                }
            };
            let shared = Arc::new(Shared {
                pid: Pid::from_child(&child),
                state: Mutex::new(State {
                    child,
                    reaped: false,
                }),
            });
            Ok((Self(Arc::clone(&shared)), Killer(shared)))
        }

        pub(super) fn wait(self) -> PtyExit {
            // Until exited, or not waitable (the reaping wait below then reports it).
            while let Err(rustix::io::Errno::INTR) = rustix::process::waitid(
                WaitId::Pid(self.0.pid),
                WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
            ) {}
            let mut state = lock(&self.0.state);
            state.reaped = true;
            match state.child.wait() {
                Ok(status) => match (status.code(), status.signal()) {
                    (Some(code), _) => PtyExit {
                        exit_code: code,
                        signal: None,
                    },
                    (None, Some(signal)) => PtyExit {
                        exit_code: 0,
                        signal: Some(signal),
                    },
                    (None, None) => PtyExit {
                        exit_code: -1,
                        signal: None,
                    },
                },
                Err(_) => PtyExit {
                    exit_code: -1,
                    signal: None,
                },
            }
        }
    }

    impl Killer {
        /// Sends `signal` (`SIGHUP` when `None`, node-pty's default).
        pub(super) fn kill(&self, signal: Option<PtySignal>) -> io::Result<()> {
            let state = lock(&self.0.state);
            if state.reaped {
                return Ok(());
            }
            let signal = match signal.unwrap_or(PtySignal::Hup) {
                PtySignal::Term => Signal::TERM,
                PtySignal::Kill => Signal::KILL,
                PtySignal::Hup => Signal::HUP,
                PtySignal::Int => Signal::INT,
            };
            rustix::process::kill_process(self.0.pid, signal).map_err(io::Error::from)
        }
    }
}

#[cfg(windows)]
mod windows {
    //! Windows: `ConPTY` has no signals, so every kill terminates the process (its handle stays
    //! open in the killer, so the pid cannot be reused meanwhile).

    use std::io;
    use std::sync::Mutex;

    use gitaverse_ports::{PtyExit, PtySignal};
    use portable_pty::{Child, ChildKiller};

    use super::lock;

    /// Waits for the child's exit (on the waiter thread).
    pub(super) struct ChildWait(Box<dyn Child + Send + Sync>);

    /// Terminates the child.
    pub(super) struct Killer(Mutex<Box<dyn ChildKiller + Send + Sync>>);

    impl ChildWait {
        #[expect(
            clippy::unnecessary_wraps,
            reason = "the same signature as the Unix version, which can fail"
        )]
        pub(super) fn new(child: Box<dyn Child + Send + Sync>) -> io::Result<(Self, Killer)> {
            let killer = Killer(Mutex::new(child.clone_killer()));
            Ok((Self(child), killer))
        }

        pub(super) fn wait(mut self) -> PtyExit {
            match self.0.wait() {
                Ok(status) => PtyExit {
                    // Windows exit codes are DWORDs (NTSTATUS values such as 0xC000013A).
                    exit_code: i32::from_ne_bytes(status.exit_code().to_ne_bytes()),
                    signal: None,
                },
                Err(_) => PtyExit {
                    exit_code: -1,
                    signal: None,
                },
            }
        }
    }

    impl Killer {
        pub(super) fn kill(&self, _signal: Option<PtySignal>) -> io::Result<()> {
            lock(&self.0).kill()
        }
    }
}

#[cfg(not(any(unix, windows)))]
compile_error!("gitaverse-adapter-pty supports Unix and Windows only");
