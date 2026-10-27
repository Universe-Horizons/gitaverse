//! In-memory `PtyPort` for tests (port of `__fixtures__/fake-pty.ts`, itself a copy of the
//! terminal module's fake).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, Release, Resolver, Result, deferred,
};
use gitaverse_ports::{
    PtyDataListener, PtyExit, PtyExitListener, PtyHandle, PtyPort, PtySignal, PtySpawnOptions,
    ShellSpec,
};

use super::lock;

type DataListener = Arc<dyn Fn(&str) + Send + Sync>;

/// One fake pseudo-terminal process (TS `FakePty`).
pub(crate) struct FakePty {
    pub(crate) pid: u32,
    size: Mutex<(u16, u16)>,
    written: Mutex<Vec<String>>,
    /// When false, SIGHUP does not end the process (SIGKILL always does).
    ends_on_hup: AtomicBool,
    data: Mutex<Vec<(u64, DataListener)>>,
    exits: Mutex<Vec<(u64, PtyExitListener)>>,
    next: AtomicU64,
    exited: Mutex<Option<PtyExit>>,
    exit_waiters: Mutex<Vec<Resolver<PtyExit>>>,
}

impl FakePty {
    fn new(pid: u32, cols: u16, rows: u16, ends_on_hup: bool) -> Arc<Self> {
        Arc::new(Self {
            pid,
            size: Mutex::new((cols, rows)),
            written: Mutex::default(),
            ends_on_hup: AtomicBool::new(ends_on_hup),
            data: Mutex::default(),
            exits: Mutex::default(),
            next: AtomicU64::new(0),
            exited: Mutex::default(),
            exit_waiters: Mutex::default(),
        })
    }

    /// Current width and height.
    pub(crate) fn size(&self) -> (u16, u16) {
        *lock(&self.size)
    }

    /// Every write, in order.
    pub(crate) fn written(&self) -> Vec<String> {
        lock(&self.written).clone()
    }

    fn has_ended(&self) -> bool {
        lock(&self.exited).is_some()
    }

    /// Test driver: the process prints.
    pub(crate) fn emit(&self, chunk: &str) {
        let listeners: Vec<DataListener> = lock(&self.data)
            .iter()
            .map(|(_, l)| Arc::clone(l))
            .collect();
        for l in listeners {
            l(chunk);
        }
    }

    /// Test driver: the process ends (once).
    pub(crate) fn end(&self, exit_code: i32) {
        let exit = PtyExit {
            exit_code,
            signal: None,
        };
        self.end_with(exit);
    }

    fn end_with(&self, exit: PtyExit) {
        {
            let mut exited = lock(&self.exited);
            if exited.is_some() {
                return;
            }
            *exited = Some(exit);
        }
        let listeners = std::mem::take(&mut *lock(&self.exits));
        for (_, l) in listeners {
            l(exit);
        }
        for waiter in std::mem::take(&mut *lock(&self.exit_waiters)) {
            waiter.resolve(exit);
        }
    }
}

struct FakePtyHandle(Arc<FakePty>);

fn fake_error(code: ErrorCode, key: &'static str) -> AppError {
    AppError::new(code, Message::new(key, key))
}

impl PtyHandle for FakePtyHandle {
    fn pid(&self) -> u32 {
        self.0.pid
    }

    fn cols(&self) -> u16 {
        lock(&self.0.size).0
    }

    fn rows(&self) -> u16 {
        lock(&self.0.size).1
    }

    fn on_data(&self, listener: PtyDataListener) -> Release {
        let id = self.0.next.fetch_add(1, Ordering::SeqCst);
        lock(&self.0.data).push((id, Arc::from(listener)));
        let weak = Arc::downgrade(&self.0);
        Release::new(move || {
            if let Some(pty) = weak.upgrade() {
                lock(&pty.data).retain(|(i, _)| *i != id);
            }
        })
    }

    fn on_exit(&self, listener: PtyExitListener) -> Release {
        // As the TS fake: a listener added after the exit is never called.
        let id = self.0.next.fetch_add(1, Ordering::SeqCst);
        lock(&self.0.exits).push((id, listener));
        let weak = Arc::downgrade(&self.0);
        Release::new(move || {
            if let Some(pty) = weak.upgrade() {
                let removed: Vec<_> = {
                    let mut exits = lock(&pty.exits);
                    let (removed, kept) = std::mem::take(&mut *exits)
                        .into_iter()
                        .partition(|(i, _)| *i == id);
                    *exits = kept;
                    removed
                };
                drop(removed);
            }
        })
    }

    fn exit(&self) -> BoxFuture<'static, PtyExit> {
        if let Some(exit) = *lock(&self.0.exited) {
            return Box::pin(std::future::ready(exit));
        }
        let (resolve, wait) = deferred::<PtyExit>();
        lock(&self.0.exit_waiters).push(resolve);
        Box::pin(async move {
            wait.await.unwrap_or(PtyExit {
                exit_code: -1,
                signal: None,
            })
        })
    }

    fn write(&self, data: &str) -> Result<()> {
        if self.0.has_ended() {
            return Err(fake_error(
                ErrorCode::PreconditionFailed,
                "terminal.pty.exited",
            ));
        }
        lock(&self.0.written).push(data.to_owned());
        Ok(())
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        if cols > 1000 || rows > 1000 {
            return Err(fake_error(ErrorCode::InvalidArgument, "terminal.pty.size"));
        }
        *lock(&self.0.size) = (cols, rows);
        Ok(())
    }

    fn kill(&self, signal: PtySignal) {
        if signal == PtySignal::Kill || self.0.ends_on_hup.load(Ordering::SeqCst) {
            self.0.end_with(PtyExit {
                exit_code: 0,
                signal: Some(1),
            });
        }
    }
}

/// One `spawn` call.
#[derive(Clone)]
pub(crate) struct Spawned {
    pub(crate) shell: ShellSpec,
    pub(crate) cwd: PathBuf,
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) pty: Arc<FakePty>,
}

/// In-memory `PtyPort` (TS `FakePtyPort`).
#[derive(Default)]
pub(crate) struct FakePtyPort {
    spawned: Mutex<Vec<Spawned>>,
    /// The error the next spawns fail with (TS `failWith`).
    pub(crate) fail_with: Mutex<Option<AppError>>,
    pid: AtomicU32,
}

impl FakePtyPort {
    pub(crate) fn new() -> Arc<Self> {
        let port = Self::default();
        port.pid.store(100, Ordering::SeqCst);
        Arc::new(port)
    }

    pub(crate) fn spawned(&self) -> Vec<Spawned> {
        lock(&self.spawned).clone()
    }

    /// The last pty spawned.
    pub(crate) fn last(&self) -> Arc<FakePty> {
        Arc::clone(&lock(&self.spawned).last().expect("nothing spawned").pty)
    }
}

impl PtyPort for FakePtyPort {
    fn spawn(
        &self,
        shell: &ShellSpec,
        options: &PtySpawnOptions,
        _opts: &CallOptions,
    ) -> Result<Box<dyn PtyHandle>> {
        if let Some(e) = lock(&self.fail_with).clone() {
            return Err(e);
        }
        let pid = self.pid.fetch_add(1, Ordering::SeqCst) + 1;
        let pty = FakePty::new(pid, options.cols, options.rows, true);
        lock(&self.spawned).push(Spawned {
            shell: shell.clone(),
            cwd: options.cwd.clone(),
            env: options.env.clone(),
            pty: Arc::clone(&pty),
        });
        Ok(Box::new(FakePtyHandle(pty)))
    }
}
