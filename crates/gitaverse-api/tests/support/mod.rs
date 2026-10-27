//! Shared test support (port of `src/__fixtures__/harness.ts`): an executor on the test thread
//! with the host-style [`Spawner`], a server with a toy method group exercising every server
//! path, connected clients and `flush`.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::type_complexity,
    reason = "test support: each test file uses part of it; broken setups fail loudly"
)]

pub(crate) mod e2e;
pub(crate) mod read_rig;

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future;
use gitaverse_api::{
    ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps, Envelope, EventScope,
    InProcessOptions, InProcessTransport, Issues, JsonValue, MethodGroup, NoParams, Payload,
    RequestContext, Spawner, Transport, Validate, api_event, api_method, check, events,
};
use gitaverse_kernel::{AppError, ErrorCode, Message, Release, Resolver, deferred};
use gitaverse_testing::{FakeClock, RecordingLogger};
use serde::{Deserialize, Serialize};

/// Runs `test` on an executor driven by the test thread, so every task the server and clients
/// spawn runs on this thread (and logs to a `RecordingLogger` installed here).
pub(crate) fn run<F, Fut>(test: F) -> Fut::Output
where
    F: FnOnce(Spawner) -> Fut,
    Fut: Future,
{
    let ex = Arc::new(smol::Executor::new());
    let spawner = spawner_of(&ex);
    let fut = test(spawner);
    smol::block_on(ex.run(fut))
}

/// A spawner over `ex`.
pub(crate) fn spawner_of(ex: &Arc<smol::Executor<'static>>) -> Spawner {
    let ex = Arc::clone(ex);
    Arc::new(move |fut| ex.spawn(fut).detach())
}

/// Lets spawned tasks and in-process deliveries run (several hops; TS `flush`).
pub(crate) async fn flush() {
    for _ in 0..64 {
        future::yield_now().await;
    }
}

/// Advances the fake clock and lets what the timers resumed run.
pub(crate) async fn advance(clock: &FakeClock, ms: u64) {
    clock.advance_and_settle(Duration::from_millis(ms)).await;
    flush().await;
}

// --- the toy group ----------------------------------------------------------------------------

/// `{ value: unknown }`, strict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EchoParams {
    pub(crate) value: JsonValue,
}

impl Validate for EchoParams {
    fn validate(&self, _issues: &mut Issues) {}
}

/// `{ value: unknown }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct EchoResult {
    pub(crate) value: JsonValue,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WaitParams {
    pub(crate) key: String,
}

impl Validate for WaitParams {
    fn validate(&self, _issues: &mut Issues) {}
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct WaitResult {
    pub(crate) done: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum FailCode {
    NotFound,
    GitFailed,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FailParams {
    pub(crate) code: FailCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stderr: Option<String>,
}

impl Validate for FailParams {
    fn validate(&self, _issues: &mut Issues) {}
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct C {
    pub(crate) c: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct B {
    pub(crate) b: Vec<C>,
}

/// `{ a: { b: [{ c: number }] }, name: string.min(1) }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct NestedParams {
    pub(crate) a: B,
    pub(crate) name: String,
}

impl Validate for NestedParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("name", |i| check::min_len(i, &self.name, 1));
    }
}

/// `z.object({}).strict()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StrictNone {}

impl Validate for StrictNone {
    fn validate(&self, _issues: &mut Issues) {}
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EmitParams {
    pub(crate) event: String,
    pub(crate) payload: JsonValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) repo_id: Option<String>,
}

impl Validate for EmitParams {
    fn validate(&self, _issues: &mut Issues) {}
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WatchParams {
    pub(crate) repo_id: String,
    pub(crate) on: bool,
}

impl Validate for WatchParams {
    fn validate(&self, _issues: &mut Issues) {}
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CtxResult {
    pub(crate) correlation_id: String,
    pub(crate) priority: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Ping {
    pub(crate) n: f64,
}

api_method! {
    pub(crate) TestEcho = "test.echo" (EchoParams) -> EchoResult;
    pub(crate) TestWait = "test.wait" (WaitParams) -> WaitResult;
    pub(crate) TestFail = "test.fail" (FailParams) -> ();
    pub(crate) TestNested = "test.nested" (NestedParams) -> ();
    pub(crate) TestThrow = "test.throw" (StrictNone) -> ();
    pub(crate) TestAborted = "test.aborted" (StrictNone) -> ();
    pub(crate) TestEmit = "test.emit" (EmitParams) -> ();
    pub(crate) TestWatch = "test.watch" (WatchParams) -> ();
    pub(crate) TestCtx = "test.ctx" (StrictNone) -> CtxResult;
    pub(crate) TestNoParams = "test.none" (NoParams) -> ();
}

api_event! {
    pub(crate) TestPing = "test.ping" (Ping);
}

/// A pending `test.wait`: its gate and the context it got.
pub(crate) struct Wait {
    pub(crate) gate: Resolver<()>,
    pub(crate) ctx: RequestContext,
}

/// The toy group's state (TS `ToyGroup`).
#[derive(Clone, Default)]
pub(crate) struct Toy {
    pub(crate) waits: Arc<Mutex<HashMap<String, Wait>>>,
    pub(crate) contexts: Arc<Mutex<Vec<RequestContext>>>,
    pub(crate) started: Arc<Mutex<u32>>,
    pub(crate) stopped: Arc<Mutex<u32>>,
}

impl Toy {
    pub(crate) fn wait_ctx(&self, key: &str) -> Option<RequestContext> {
        self.waits.lock().unwrap().get(key).map(|w| w.ctx.clone())
    }

    pub(crate) fn release(&self, key: &str) {
        if let Some(w) = self.waits.lock().unwrap().get(key) {
            w.gate.resolve(());
        }
    }

    pub(crate) fn started(&self) -> u32 {
        *self.started.lock().unwrap()
    }

    pub(crate) fn stopped(&self) -> u32 {
        *self.stopped.lock().unwrap()
    }

    /// The group (TS `toyGroup().group`).
    pub(crate) fn group(&self) -> MethodGroup {
        let contexts = Arc::clone(&self.contexts);
        let waits = Arc::clone(&self.waits);
        let (started, stopped) = (Arc::clone(&self.started), Arc::clone(&self.stopped));
        MethodGroup::builder("toy")
            .method::<TestEcho, _, _>(move |ctx, p| {
                contexts.lock().unwrap().push(ctx);
                async move { Ok(EchoResult { value: p.value }) }
            })
            .method::<TestWait, _, _>(move |ctx, p| {
                let waits = Arc::clone(&waits);
                async move {
                    // Registered when the handler runs (not when its future is built).
                    let (gate, opened) = deferred::<()>();
                    waits.lock().unwrap().insert(
                        p.key.clone(),
                        Wait {
                            gate,
                            ctx: ctx.clone(),
                        },
                    );
                    let cancelled = ctx.cancel().cancelled();
                    future::or(
                        async {
                            opened.await;
                        },
                        async {
                            cancelled.await;
                        },
                    )
                    .await;
                    if ctx.cancel().is_cancelled() {
                        Err(AppError::cancelled())
                    } else {
                        Ok(WaitResult { done: true })
                    }
                }
            })
            .method::<TestFail, _, _>(|_ctx, p| async move {
                let code = match p.code {
                    FailCode::NotFound => ErrorCode::NotFound,
                    FailCode::GitFailed => ErrorCode::GitFailed,
                    FailCode::Conflict => ErrorCode::Conflict,
                };
                let name = format!("{:?}", p.code);
                let mut error = AppError::new(
                    code,
                    Message::new("test.fail", "failed with {code}").with_param("code", name),
                )
                .with_cause_message("internal cause");
                if let Some(stderr) = p.stderr {
                    error = error.with_stderr_tail(stderr).with_exit_code(1);
                }
                Err::<(), _>(error)
            })
            .method::<TestNested, _, _>(|_ctx, _p| async { Ok(()) })
            .method::<TestThrow, _, _>(|_ctx, _p| async {
                #[allow(clippy::panic, reason = "the toy handler's defect")]
                {
                    panic!("boom with https://user:hunter2@example.com/x");
                }
            })
            .method::<TestAborted, _, _>(|_ctx, _p| async {
                Err(AppError::timeout(Duration::from_millis(5)))
            })
            .method::<TestEmit, _, _>(|ctx, p| async move {
                let scope = p.repo_id.map_or_else(EventScope::all, EventScope::repo);
                ctx.sink()
                    .emit_payload(&p.event, Payload::value(p.payload), scope);
                Ok(())
            })
            .method::<TestWatch, _, _>(|ctx, p| async move {
                if p.on {
                    ctx.watch_repo(&p.repo_id);
                } else {
                    ctx.unwatch_repo(&p.repo_id);
                }
                Ok(())
            })
            .method::<TestCtx, _, _>(|ctx, _p| async move {
                let priority = serde_json::to_value(ctx.priority())
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default();
                Ok(CtxResult {
                    correlation_id: ctx.correlation_id().to_owned(),
                    priority,
                })
            })
            .method::<TestNoParams, _, _>(|_ctx, _p| async { Ok(()) })
            .event::<TestPing>()
            .event::<events::RepoChanged>()
            .event::<events::GraphProgress>()
            .on_start(move |_sink| {
                *started.lock().unwrap() += 1;
                Release::new(move || *stopped.lock().unwrap() += 1)
            })
            .build()
    }
}

/// A connected in-process client.
pub(crate) struct Connected {
    pub(crate) client: ApiClient,
    pub(crate) client_end: Arc<InProcessTransport>,
    pub(crate) server_end: Arc<InProcessTransport>,
}

/// A server with the toy group and in-process connections (TS `Rig`).
pub(crate) struct Rig {
    pub(crate) server: ApiServer,
    pub(crate) clock: FakeClock,
    pub(crate) logger: RecordingLogger,
    pub(crate) toy: Toy,
    pub(crate) spawn: Spawner,
    attachments: Mutex<Vec<Release>>,
}

impl Rig {
    /// Connects a new client (TS `connect`).
    pub(crate) fn connect(&self) -> Connected {
        self.connect_with(InProcessOptions::default())
    }

    /// Connects a new client with transport options.
    pub(crate) fn connect_with(&self, opts: InProcessOptions) -> Connected {
        let (client_end, server_end) = InProcessTransport::pair_with(opts);
        let release = self
            .server
            .attach(Arc::clone(&server_end) as Arc<dyn Transport>);
        self.attachments.lock().unwrap().push(release);
        let client = ApiClient::new(
            Arc::clone(&client_end) as Arc<dyn Transport>,
            ApiClientOptions::new(Arc::clone(&self.spawn)),
        );
        Connected {
            client,
            client_end,
            server_end,
        }
    }

    /// Keeps an attachment for the rig's lifetime.
    pub(crate) fn keep(&self, release: Release) {
        self.attachments.lock().unwrap().push(release);
    }
}

/// The limits with some windows changed.
pub(crate) fn limits(
    changed_coalesce_ms: Option<u64>,
    progress_throttle_ms: Option<u64>,
) -> ApiLimits {
    let mut l = ApiLimits::default();
    if let Some(ms) = changed_coalesce_ms {
        l.changed_coalesce = Duration::from_millis(ms);
    }
    if let Some(ms) = progress_throttle_ms {
        l.progress_throttle = Duration::from_millis(ms);
    }
    l
}

/// A server with the toy group (and `extra` groups).
pub(crate) fn rig_with(spawn: &Spawner, limits: ApiLimits, extra: Vec<MethodGroup>) -> Rig {
    let clock = FakeClock::new();
    let logger = RecordingLogger::new();
    let toy = Toy::default();
    let mut groups = vec![toy.group()];
    groups.extend(extra);
    let server = ApiServer::new(ApiServerDeps {
        groups,
        clock: Arc::new(clock.clone()),
        limits,
        spawn: Arc::clone(spawn),
    })
    .expect("server");
    Rig {
        server,
        clock,
        logger,
        toy,
        spawn: Arc::clone(spawn),
        attachments: Mutex::new(Vec::new()),
    }
}

/// A server with the toy group and the default limits.
pub(crate) fn rig(spawn: &Spawner) -> Rig {
    rig_with(spawn, ApiLimits::default(), Vec::new())
}

/// A JSON number value.
pub(crate) fn num(n: f64) -> JsonValue {
    JsonValue::Number(n)
}

/// Decides whether a [`ManualTransport`] refuses a frame; it may also answer through the inbox.
pub(crate) type SendHook =
    Box<dyn Fn(&Envelope, &async_channel::Sender<Envelope>) -> bool + Send + Sync>;

/// A transport the test drives by hand (the TS object-literal transports): records what is
/// sent, refuses frames the hook says to refuse, reads frames the test puts in its inbox, and
/// has no close notification.
pub(crate) struct ManualTransport {
    pub(crate) sent: Mutex<Vec<Envelope>>,
    pub(crate) inbox: (
        async_channel::Sender<Envelope>,
        async_channel::Receiver<Envelope>,
    ),
    pub(crate) sends: Mutex<usize>,
    hook: SendHook,
}

impl ManualTransport {
    pub(crate) fn new(
        hook: impl Fn(&Envelope, &async_channel::Sender<Envelope>) -> bool + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            sent: Mutex::default(),
            inbox: async_channel::unbounded(),
            sends: Mutex::new(0),
            hook: Box::new(hook),
        })
    }
}

impl Transport for ManualTransport {
    fn send(&self, frame: Envelope) -> gitaverse_kernel::Result<()> {
        *self.sends.lock().unwrap() += 1;
        if (self.hook)(&frame, &self.inbox.0) {
            return Err(AppError::internal("DataCloneError"));
        }
        self.sent.lock().unwrap().push(frame);
        Ok(())
    }

    fn recv(&self) -> gitaverse_kernel::BoxFuture<'_, Option<Envelope>> {
        Box::pin(async move { self.inbox.1.recv().await.ok() })
    }

    fn close(&self) {}

    fn is_closed(&self) -> bool {
        false
    }

    fn on_close(&self, _f: Box<dyn FnOnce() + Send>) -> Release {
        Release::noop()
    }
}

/// Collects every frame `transport` receives (a reader task on `spawn`); dropping the handle
/// stops it.
pub(crate) fn collect<T: Transport + ?Sized>(
    spawn: &Spawner,
    transport: &Arc<T>,
) -> (Arc<Mutex<Vec<Envelope>>>, Release) {
    let frames: Arc<Mutex<Vec<Envelope>>> = Arc::default();
    let (into, reader) = (Arc::clone(&frames), Arc::clone(transport));
    let stop = gitaverse_kernel::CancellationToken::new();
    let stopped = stop.clone();
    spawn(Box::pin(async move {
        loop {
            let next = future::or(async { reader.recv().await }, async {
                stopped.cancelled().await;
                None
            })
            .await;
            match next {
                Some(f) => into.lock().unwrap().push(f),
                None => return,
            }
        }
    }));
    (frames, Release::new(move || stop.cancel()))
}
