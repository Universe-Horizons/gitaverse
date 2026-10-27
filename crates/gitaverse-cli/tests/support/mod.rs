//! The rig of the CLI's unit tests (port of the `rig` of `cli/run.test.ts`): a stub core whose
//! client talks to a scripted transport (answers by method name, every request and `cancel`
//! frame recorded), recorded `create_core` options, captured output streams and an executor on
//! the test thread.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    reason = "test support: each test binary uses part of it; broken setups fail loudly"
)]

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_api::{
    ApiClient, ApiClientOptions, Envelope, ErrorDto, MessageDto, Payload, Spawner, Transport,
};
use gitaverse_cli::{CliCore, CliIo, RunCliOptions, TextSink, run_cli};
use gitaverse_host::CoreOptions;
use gitaverse_kernel::{BoxFuture, ErrorCode, Release};
use serde_json::{Map, Value, json};
use smol::channel::{Receiver, Sender};

/// Locks a test mutex (a poisoned one is still usable).
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `test` on an executor driven by the test thread.
pub fn run<F, Fut>(test: F) -> Fut::Output
where
    F: FnOnce(Spawner) -> Fut,
    Fut: Future,
{
    gitaverse_testing::keep_tracing_interest();
    let ex = Arc::new(smol::Executor::new());
    let spawner: Spawner = {
        let ex = Arc::clone(&ex);
        Arc::new(move |fut| ex.spawn(fut).detach())
    };
    let fut = test(spawner);
    smol::block_on(ex.run(fut))
}

/// A stream that records what is written, one entry per write.
#[derive(Default)]
pub struct Capture {
    writes: Mutex<Vec<String>>,
}

impl Capture {
    /// Every write, in order.
    pub fn writes(&self) -> Vec<String> {
        lock(&self.writes).clone()
    }

    /// Everything written.
    pub fn text(&self) -> String {
        lock(&self.writes).concat()
    }
}

impl TextSink for Capture {
    fn write(&self, text: &str) {
        lock(&self.writes).push(text.to_owned());
    }
}

/// An answer of the scripted core.
#[derive(Clone)]
pub enum Answer {
    /// The result, as JSON.
    Ok(Value),
    /// The error.
    Err(ErrorDto),
    /// Computed from the parameters.
    With(Arc<dyn Fn(&Value) -> Answer + Send + Sync>),
    /// Never answered (the call waits for its cancellation).
    Pending,
    /// The stub panics (TS: the stub throws).
    Panic(String),
}

/// `Answer::Ok` of `value`.
pub fn ok(value: Value) -> Answer {
    Answer::Ok(value)
}

/// An answer computed from the parameters.
pub fn with(f: impl Fn(&Value) -> Answer + Send + Sync + 'static) -> Answer {
    Answer::With(Arc::new(f))
}

/// An error of `code` with key `k` and `fallback` (TS `failure`).
pub fn failure(code: ErrorCode, fallback: &str) -> Answer {
    Answer::Err(error(code, fallback))
}

/// The `ErrorDto` of [`failure`].
pub fn error(code: ErrorCode, fallback: &str) -> ErrorDto {
    ErrorDto {
        code,
        message: MessageDto {
            key: "k".to_owned(),
            fallback: fallback.to_owned(),
            params: None,
        },
        retryable: false,
        details: Map::new(),
    }
}

/// One request the scripted core received.
#[derive(Debug, Clone)]
pub struct Call {
    /// The request id.
    pub id: String,
    /// The method.
    pub method: String,
    /// The parameters as JSON.
    pub params: Value,
}

/// A transport whose peer is a script: requests are answered from the table, every frame is
/// recorded.
pub struct ScriptedTransport {
    table: Mutex<HashMap<String, Answer>>,
    calls: Arc<Mutex<Vec<Call>>>,
    cancels: Arc<Mutex<Vec<String>>>,
    tx: Sender<Envelope>,
    rx: Receiver<Envelope>,
    closed: AtomicBool,
    on_close: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
}

impl ScriptedTransport {
    fn answer(&self, id: String, answer: Answer, params: &Value) {
        match answer {
            Answer::Ok(result) => {
                let _ = self.tx.try_send(Envelope::Response {
                    id,
                    result: Payload::Json(result),
                });
            }
            Answer::Err(error) => {
                let _ = self.tx.try_send(Envelope::Error { id, error });
            }
            Answer::With(f) => self.answer(id, f(params), params),
            Answer::Pending => {}
            Answer::Panic(text) => panic!("{text}"),
        }
    }
}

impl Transport for ScriptedTransport {
    fn send(&self, frame: Envelope) -> gitaverse_kernel::Result<()> {
        match frame {
            Envelope::Request {
                id, method, params, ..
            } => {
                let params = params.to_json().unwrap_or(Value::Null);
                lock(&self.calls).push(Call {
                    id: id.clone(),
                    method: method.clone(),
                    params: params.clone(),
                });
                let answer = lock(&self.table)
                    .get(&method)
                    .cloned()
                    .unwrap_or_else(|| panic!("unscripted call {method}"));
                self.answer(id, answer, &params);
            }
            Envelope::Cancel { id } => lock(&self.cancels).push(id),
            _ => {}
        }
        Ok(())
    }

    fn recv(&self) -> BoxFuture<'_, Option<Envelope>> {
        Box::pin(async move { self.rx.recv().await.ok() })
    }

    fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.rx.close();
        let listeners = std::mem::take(&mut *lock(&self.on_close));
        for f in listeners {
            f();
        }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn on_close(&self, f: Box<dyn FnOnce() + Send>) -> Release {
        if self.is_closed() {
            f();
        } else {
            lock(&self.on_close).push(f);
        }
        Release::noop()
    }
}

/// The stub core: a client over the scripted transport and a dispose counter.
pub struct StubCore {
    client: ApiClient,
    disposed: Arc<AtomicUsize>,
}

impl CliCore for StubCore {
    fn client(&self) -> &ApiClient {
        &self.client
    }

    fn dispose(&self) -> BoxFuture<'_, ()> {
        self.disposed.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(()))
    }
}

/// The rig of one test (TS `Rig`).
pub struct Rig {
    pub calls: Arc<Mutex<Vec<Call>>>,
    pub cancels: Arc<Mutex<Vec<String>>>,
    pub created: Arc<Mutex<Vec<CoreOptions>>>,
    pub disposed: Arc<AtomicUsize>,
    pub stdout: Arc<Capture>,
    pub stderr: Arc<Capture>,
    table: Arc<Mutex<HashMap<String, Answer>>>,
    /// Applied to the options of each run (TS `extra`).
    pub extra: Arc<dyn Fn(&mut RunCliOptions) + Send + Sync>,
}

/// A rig whose core answers `answers` (plus `repos.open`, `repos.close` and `graph.close`).
pub fn rig(answers: Vec<(&str, Answer)>) -> Rig {
    rig_with(answers, |_| {})
}

/// [`rig`] with changes to the run options (TS `extra`).
pub fn rig_with(
    answers: Vec<(&str, Answer)>,
    extra: impl Fn(&mut RunCliOptions) + Send + Sync + 'static,
) -> Rig {
    let mut table: HashMap<String, Answer> = HashMap::from([
        (
            "repos.open".to_owned(),
            // TS answered `info: {}`; the Rust client decodes results, so the info is whole.
            ok(json!({
                "repoId": "repo-1",
                "info": {
                    "id": "repo-1",
                    "worktree": "/r",
                    "gitDir": "/r/.git",
                    "commonDir": "/r/.git",
                    "isBare": false,
                    "isShallow": false,
                    "objectFormat": "sha1",
                },
            })),
        ),
        ("repos.close".to_owned(), ok(Value::Null)),
        ("graph.close".to_owned(), ok(Value::Null)),
    ]);
    for (method, answer) in answers {
        table.insert(method.to_owned(), answer);
    }
    Rig {
        calls: Arc::default(),
        cancels: Arc::default(),
        created: Arc::default(),
        disposed: Arc::default(),
        stdout: Arc::default(),
        stderr: Arc::default(),
        table: Arc::new(Mutex::new(table)),
        extra: Arc::new(extra),
    }
}

impl Rig {
    /// The options of a run on `spawn`: the stub `create`, then the test's changes.
    pub fn options(&self, spawn: Spawner) -> RunCliOptions {
        let mut o = RunCliOptions::new(spawn);
        let created = Arc::clone(&self.created);
        let calls = Arc::clone(&self.calls);
        let cancels = Arc::clone(&self.cancels);
        let disposed = Arc::clone(&self.disposed);
        let table = Arc::clone(&self.table);
        o.create = Some(Arc::new(move |options: CoreOptions| {
            let spawn = Arc::clone(&options.spawn);
            lock(&created).push(options);
            let (tx, rx) = smol::channel::unbounded();
            let transport = Arc::new(ScriptedTransport {
                table: Mutex::new(lock(&table).clone()),
                calls: Arc::clone(&calls),
                cancels: Arc::clone(&cancels),
                tx,
                rx,
                closed: AtomicBool::new(false),
                on_close: Mutex::default(),
            });
            let client = ApiClient::new(transport, ApiClientOptions::new(spawn));
            let core: Box<dyn CliCore> = Box::new(StubCore {
                client,
                disposed: Arc::clone(&disposed),
            });
            Box::pin(std::future::ready(Ok(core)))
        }));
        (self.extra)(&mut o);
        o
    }

    /// The I/O of the rig.
    pub fn io(&self) -> CliIo {
        CliIo {
            stdout: Arc::clone(&self.stdout) as Arc<dyn TextSink>,
            stderr: Arc::clone(&self.stderr) as Arc<dyn TextSink>,
        }
    }

    /// Runs the CLI with `args` on an executor of the test thread.
    pub fn run(&self, args: &[&str]) -> u8 {
        run(|spawn| async move { self.run_on(spawn, args).await })
    }

    /// Runs the CLI with `args` on `spawn`.
    pub async fn run_on(&self, spawn: Spawner, args: &[&str]) -> u8 {
        let options = self.options(spawn);
        run_cli(args.iter().copied(), &self.io(), options).await
    }

    /// Everything written to stdout.
    pub fn out(&self) -> String {
        self.stdout.text()
    }

    /// Everything written to stderr.
    pub fn err_text(&self) -> String {
        self.stderr.text()
    }

    /// The methods called, in order.
    pub fn methods(&self) -> Vec<String> {
        lock(&self.calls).iter().map(|c| c.method.clone()).collect()
    }

    /// The `i`-th call.
    pub fn call(&self, i: usize) -> Call {
        lock(&self.calls)[i].clone()
    }

    /// How many cores were created.
    pub fn created_count(&self) -> usize {
        lock(&self.created).len()
    }

    /// How often a core was disposed.
    pub fn disposed_count(&self) -> usize {
        self.disposed.load(Ordering::SeqCst)
    }
}

/// A `GraphRowsDto` of `count` rows from `from` (TS `rowsDto`), as JSON with the binary column
/// markers.
pub fn rows_dto(from: u64, count: u64) -> Value {
    let n = usize::try_from(count).unwrap();
    let dto = gitaverse_api::GraphRowsDto {
        from,
        count,
        oids: (0..count).map(|i| format!("{:0>40}", from + i)).collect(),
        lanes: vec![0; n],
        colors: vec![0; n],
        author_ids: vec![-1; n],
        times: vec![0.0; n],
        flags: vec![0; n],
        subjects: (0..count).map(|i| format!("commit {}", from + i)).collect(),
        edge_offsets: vec![0; n + 1],
        edges: Vec::new(),
        labels: Vec::new(),
        synthetic: Vec::new(),
        authors: Vec::new(),
    };
    serde_json::to_value(dto).unwrap()
}
