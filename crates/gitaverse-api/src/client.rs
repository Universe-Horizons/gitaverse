//! `ApiClient`: typed calls and event subscriptions over a transport. Port of
//! `packages/api/src/client.ts` (rust-coding-standards.md §14.7).

use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_lite::Stream;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, Deferred, ErrorCode, EventBus, LinkedToken, Priority,
    Release, Resolver, TimeoutToken, TimerSource, deferred,
};

use crate::envelope::{Envelope, Payload, RequestMeta};
use crate::error_dto::ErrorDto;
use crate::method::{Event, Method};
use crate::method_group::Spawner;
use crate::transport::Transport;
use crate::validate::decode_payload;

/// Options of [`ApiClient::call`] (TS `ApiCallOptions`).
#[derive(Debug, Clone, Default)]
pub struct ApiCallOptions {
    /// Cancelling it answers the call with the token's reason (`Cancelled`, `Timeout`) at once
    /// and sends a `cancel` frame.
    pub cancel: Option<CancellationToken>,
    /// Deadline. The server enforces it with its clock and answers `Timeout`; a client built
    /// with a clock enforces it too, so a call never hangs on a dead peer.
    pub timeout: Option<Duration>,
    /// Scheduling priority handed to the services (server default `interactive`).
    pub priority: Option<Priority>,
    /// Correlation id of the request's log records (server default `<connection>:<id>`).
    pub correlation_id: Option<String>,
    /// Request id to use (so the caller can [`ApiClient::cancel`] it); must be unique while
    /// pending.
    pub request_id: Option<String>,
}

impl From<&CallOptions> for ApiCallOptions {
    fn from(o: &CallOptions) -> Self {
        Self {
            cancel: Some(o.cancel.clone()),
            timeout: o.timeout,
            priority: o.priority,
            correlation_id: o.correlation_id.clone(),
            request_id: None,
        }
    }
}

/// Options of [`ApiClient::new`] (TS `ApiClientOptions`).
#[derive(Clone)]
pub struct ApiClientOptions {
    /// Prefix of generated request ids (default `r`).
    pub id_prefix: Option<String>,
    /// Enables client-side enforcement of [`ApiCallOptions::timeout`] (the call answers
    /// `Timeout` and cancels the request even when the server never answers).
    pub clock: Option<Arc<dyn TimerSource>>,
    /// The host's executor, which runs the client's reader task.
    pub spawn: Spawner,
}

impl ApiClientOptions {
    /// Options with the default prefix and no clock.
    pub fn new(spawn: Spawner) -> Self {
        Self {
            id_prefix: None,
            clock: None,
            spawn,
        }
    }
}

impl fmt::Debug for ApiClientOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiClientOptions")
            .field("id_prefix", &self.id_prefix)
            .field("clock", &self.clock.is_some())
            .finish_non_exhaustive()
    }
}

/// An event as the client's bus carries it.
#[derive(Debug, Clone)]
pub struct ClientEvent {
    /// The event name.
    pub name: String,
    /// Its payload (typed in process, JSON from a text transport).
    pub payload: Payload,
}

struct PendingCall {
    resolve: Resolver<Result<Payload, ErrorDto>>,
    guard: Option<Release>,
    _linked: Option<LinkedToken>,
    _deadline: Option<TimeoutToken>,
}

struct ClientInner {
    transport: Arc<dyn Transport>,
    pending: Mutex<HashMap<String, PendingCall>>,
    events: EventBus<ClientEvent>,
    registration: Mutex<Option<Release>>,
    id_prefix: String,
    clock: Option<Arc<dyn TimerSource>>,
    next: AtomicU64,
    disposed: AtomicBool,
    closed: AtomicBool,
    stop: CancellationToken,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn connection_closed() -> ErrorDto {
    ErrorDto::new(
        ErrorCode::Io,
        "error.api.connectionClosed",
        "The connection to the core closed.",
    )
}

fn client_disposed() -> ErrorDto {
    ErrorDto::new(
        ErrorCode::Cancelled,
        "error.api.clientDisposed",
        "The API client is disposed.",
    )
}

fn internal() -> ErrorDto {
    ErrorDto::new(ErrorCode::Internal, "error.api.internal", "Internal error.")
}

/// Typed client of an `ApiServer` (TS `ApiClient`). Never fails for expected failures: every
/// call resolves to a `Result` whose error is the server's (redacted) [`ErrorDto`]. Cheap to
/// clone (clones share the client).
#[derive(Clone)]
pub struct ApiClient {
    inner: Arc<ClientInner>,
}

impl fmt::Debug for ApiClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiClient")
            .field("pending", &self.pending_count())
            .finish_non_exhaustive()
    }
}

impl ApiClient {
    /// A client over `transport`; spawns its reader task on `opts.spawn`.
    pub fn new(transport: Arc<dyn Transport>, opts: ApiClientOptions) -> Self {
        let inner = Arc::new(ClientInner {
            transport: Arc::clone(&transport),
            pending: Mutex::default(),
            events: EventBus::new(),
            registration: Mutex::new(None),
            id_prefix: opts.id_prefix.unwrap_or_else(|| "r".to_owned()),
            clock: opts.clock,
            next: AtomicU64::new(0),
            disposed: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            stop: CancellationToken::new(),
        });
        let weak = Arc::downgrade(&inner);
        let registration = transport.on_close(Box::new(move || {
            if let Some(inner) = weak.upgrade() {
                inner.on_closed();
            }
        }));
        *lock(&inner.registration) = Some(registration);
        let reader = Arc::downgrade(&inner);
        let stop = inner.stop.clone();
        (opts.spawn)(Box::pin(async move {
            ClientInner::read(reader, transport, stop).await;
        }));
        Self { inner }
    }

    /// Number of calls awaiting an answer.
    pub fn pending_count(&self) -> usize {
        lock(&self.inner.pending).len()
    }

    /// Calls `M` with `params`. Resolves with the result, or with the server's error
    /// (`InvalidArgument` with field paths, `NotFound` for an unknown method, the handler's
    /// error, ...). The request is sent at once; cancelling `opts.cancel`, dropping the
    /// returned future or [`cancel`](Self::cancel) answers `Cancelled` and tells the server.
    pub fn call<M: Method>(&self, params: M::Params, opts: &ApiCallOptions) -> ApiCall<M::Result> {
        let call = self.call_payload(M::NAME, Payload::value(params), opts);
        call.map_result(|payload| {
            decode_payload::<M::Result>(payload).map_err(|issues| {
                tracing::error!(
                    component = "ApiClient",
                    method = M::NAME,
                    issues = ?issues,
                    "result does not decode"
                );
                internal()
            })
        })
    }

    /// Calls `method` with a payload of any shape (dynamic callers: the CLI's `--json`, a
    /// bridge). The result is the payload as received.
    pub fn call_payload(
        &self,
        method: &str,
        params: Payload,
        opts: &ApiCallOptions,
    ) -> ApiCall<Payload> {
        let inner = &self.inner;
        if inner.disposed.load(Ordering::SeqCst) {
            return ApiCall::ready(Err(client_disposed()));
        }
        if inner.closed.load(Ordering::SeqCst) || inner.transport.is_closed() {
            return ApiCall::ready(Err(connection_closed()));
        }
        let deadline = match (&inner.clock, opts.timeout) {
            (Some(clock), Some(timeout)) => {
                Some(CancellationToken::with_timeout(&**clock, timeout))
            }
            _ => None,
        };
        let linked = deadline.as_ref().map(|d| {
            let mut sources = vec![d.token()];
            if let Some(c) = &opts.cancel {
                sources.push(c);
            }
            CancellationToken::linked(&sources)
        });
        let signal: Option<CancellationToken> = linked
            .as_ref()
            .map(|l| l.token().clone())
            .or_else(|| opts.cancel.clone());
        if let Some(reason) = signal.as_ref().and_then(CancellationToken::reason) {
            return ApiCall::ready(Err(ErrorDto::from_app_error(&reason)));
        }
        let id = opts.request_id.clone().unwrap_or_else(|| {
            let n = inner.next.fetch_add(1, Ordering::SeqCst) + 1;
            format!("{}{n}", inner.id_prefix)
        });
        let (resolve, answer) = deferred();
        {
            let mut pending = lock(&inner.pending);
            if pending.contains_key(&id) {
                drop(pending);
                let error = AppError::new(
                    ErrorCode::InvalidArgument,
                    gitaverse_kernel::Message::new(
                        "error.api.duplicateId",
                        "Request id {id} is in use.",
                    )
                    .with_param("id", id.clone()),
                );
                return ApiCall::ready(Err(ErrorDto::from_app_error(&error)));
            }
            pending.insert(
                id.clone(),
                PendingCall {
                    resolve,
                    guard: None,
                    _linked: linked,
                    _deadline: deadline,
                },
            );
        }
        if let Some(signal) = signal {
            let weak = Arc::downgrade(inner);
            let call_id = id.clone();
            let guard = signal.on_cancel(move |reason| {
                if let Some(inner) = weak.upgrade() {
                    inner.settle(&call_id, Err(ErrorDto::from_app_error(reason)), true);
                }
            });
            let leftover = match lock(&inner.pending).get_mut(&id) {
                Some(entry) => {
                    entry.guard = Some(guard);
                    None
                }
                None => Some(guard),
            };
            drop(leftover);
        }
        let meta = RequestMeta {
            correlation_id: opts.correlation_id.clone(),
            priority: opts.priority,
            timeout_ms: opts
                .timeout
                .map(|t| u64::try_from(t.as_millis()).unwrap_or(u64::MAX)),
        };
        let has_meta = meta != RequestMeta::default();
        let frame = Envelope::Request {
            id: id.clone(),
            method: method.to_owned(),
            params,
            meta: has_meta.then_some(meta),
        };
        if let Err(e) = inner.transport.send(frame) {
            // The transport refused the frame (closed port, parameters it cannot encode).
            let error = AppError::new(
                ErrorCode::InvalidArgument,
                gitaverse_kernel::Message::new(
                    "error.api.sendFailed",
                    "The request could not be sent.",
                ),
            )
            .with_cause_message(e.message().fallback.as_ref());
            inner.settle(&id, Err(ErrorDto::from_app_error(&error)), false);
        }
        ApiCall {
            state: CallState::Waiting {
                id,
                answer,
                client: Arc::downgrade(inner),
            },
            map: Box::new(Ok),
            _result: PhantomData,
        }
    }

    /// Subscribes `f` to event `E`; dropping (or releasing) the handle unsubscribes. Called on
    /// the client's reader task in frame order. A JSON payload that does not decode into
    /// `E::Payload` is dropped and logged at `warn`.
    pub fn on<E: Event>(&self, f: impl Fn(&E::Payload) + Send + Sync + 'static) -> Release {
        self.inner.events.on(move |event: &ClientEvent| {
            if event.name == E::NAME {
                with_typed::<E::Payload>(E::NAME, &event.payload, &f);
            }
        })
    }

    /// Subscribes `f` to every event, untyped (bridges, diagnostics).
    pub fn on_any(&self, f: impl Fn(&ClientEvent) + Send + Sync + 'static) -> Release {
        self.inner.events.on(f)
    }

    /// The payloads of event `E` as a stream (for async consumers such as the UI); dropping
    /// the stream unsubscribes.
    pub fn subscribe<E: Event>(&self) -> EventStream<E::Payload> {
        let (tx, rx) = async_channel::unbounded();
        let release = self.on::<E>(move |payload| {
            drop(tx.try_send(payload.clone()));
        });
        EventStream {
            rx: Box::pin(rx),
            _release: release,
        }
    }

    /// Cancels a pending call: answers it `Cancelled` and tells the server. Unknown ids are
    /// ignored.
    pub fn cancel(&self, request_id: &str) {
        self.inner.settle(
            request_id,
            Err(ErrorDto::from_app_error(&AppError::cancelled())),
            true,
        );
    }

    /// Answers every pending call `Cancelled` (`error.api.clientDisposed`), drops listeners and
    /// closes the transport. Idempotent.
    pub fn dispose(&self) {
        let inner = &self.inner;
        if inner.disposed.swap(true, Ordering::SeqCst) {
            return;
        }
        inner.fail_all(&client_disposed());
        let registration = lock(&inner.registration).take();
        drop(registration);
        inner.events.clear();
        inner.stop.cancel();
        inner.transport.close();
    }
}

/// Calls `f` with the typed payload: the shared value itself in process, else the decoded JSON.
fn with_typed<T>(event: &str, payload: &Payload, f: &dyn Fn(&T))
where
    T: serde::de::DeserializeOwned + Clone + Any + Send + Sync,
{
    if let Payload::Value(v) = payload
        && let Ok(typed) = Arc::clone(v).into_any().downcast::<T>()
    {
        f(&typed);
        return;
    }
    match decode_payload::<T>(payload.clone()) {
        Ok(value) => f(&value),
        Err(issues) => {
            tracing::warn!(
                component = "ApiClient",
                event,
                issues = ?issues,
                "invalid event payload dropped"
            );
        }
    }
}

impl ClientInner {
    async fn read(inner: Weak<Self>, transport: Arc<dyn Transport>, stop: CancellationToken) {
        loop {
            let stopped = stop.cancelled();
            let next = futures_lite::future::or(async { transport.recv().await }, async {
                stopped.await;
                None
            })
            .await;
            let Some(inner) = inner.upgrade() else { return };
            let Some(frame) = next else {
                if !stop.is_cancelled() {
                    inner.on_closed();
                }
                return;
            };
            inner.on_frame(frame);
        }
    }

    fn on_closed(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.fail_all(&connection_closed());
    }

    fn on_frame(&self, frame: Envelope) {
        match frame {
            Envelope::Response { id, result } => self.settle(&id, Ok(result), false),
            Envelope::Error { id, error } => self.settle(&id, Err(error), false),
            Envelope::Event { event, payload } => self.events.emit(&ClientEvent {
                name: event,
                payload,
            }),
            // Servers do not call clients.
            Envelope::Request { .. } | Envelope::Cancel { .. } => {}
        }
    }

    fn fail_all(&self, error: &ErrorDto) {
        let ids: Vec<String> = lock(&self.pending).keys().cloned().collect();
        for id in ids {
            self.settle(&id, Err(error.clone()), false);
        }
    }

    fn settle(&self, id: &str, result: Result<Payload, ErrorDto>, notify_server: bool) {
        let Some(call) = lock(&self.pending).remove(id) else {
            return;
        };
        let PendingCall {
            resolve,
            guard,
            _linked,
            _deadline,
        } = call;
        drop(guard);
        if notify_server {
            // The connection may be gone; the server cancels in-flight requests of dead
            // connections itself.
            drop(self.transport.send(Envelope::Cancel { id: id.to_owned() }));
        }
        resolve.resolve(result);
    }
}

enum CallState {
    Ready(Option<Result<Payload, ErrorDto>>),
    Waiting {
        id: String,
        answer: Deferred<Result<Payload, ErrorDto>>,
        client: Weak<ClientInner>,
    },
    Done,
}

type MapFn<T> = Box<dyn FnMut(Payload) -> Result<T, ErrorDto> + Send>;

/// A call in flight ([`ApiClient::call`]): resolves to the result or the server's error.
/// Dropping it before it resolves cancels the request (a `cancel` frame is sent).
#[must_use = "dropping an ApiCall cancels the request"]
pub struct ApiCall<T> {
    state: CallState,
    map: MapFn<T>,
    _result: PhantomData<fn() -> T>,
}

impl<T> fmt::Debug for ApiCall<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = match &self.state {
            CallState::Ready(_) => "ready",
            CallState::Waiting { .. } => "waiting",
            CallState::Done => "done",
        };
        f.debug_struct("ApiCall")
            .field("state", &state)
            .finish_non_exhaustive()
    }
}

impl ApiCall<Payload> {
    fn ready(result: Result<Payload, ErrorDto>) -> Self {
        Self {
            state: CallState::Ready(Some(result)),
            map: Box::new(Ok),
            _result: PhantomData,
        }
    }

    fn map_result<T: 'static>(
        mut self,
        f: impl FnMut(Payload) -> Result<T, ErrorDto> + Send + 'static,
    ) -> ApiCall<T> {
        let state = std::mem::replace(&mut self.state, CallState::Done);
        ApiCall {
            state,
            map: Box::new(f),
            _result: PhantomData,
        }
    }
}

impl<T> ApiCall<T> {
    /// The request id, while the call waits for its answer.
    pub fn id(&self) -> Option<&str> {
        match &self.state {
            CallState::Waiting { id, .. } => Some(id),
            _ => None,
        }
    }
}

impl<T> Future for ApiCall<T> {
    type Output = Result<T, ErrorDto>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let outcome = match &mut this.state {
            CallState::Ready(result) => result.take().unwrap_or_else(|| Err(internal())),
            CallState::Waiting { answer, .. } => match Pin::new(answer).poll(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(result)) => result,
                Poll::Ready(None) => Err(client_disposed()),
            },
            CallState::Done => Err(internal()),
        };
        this.state = CallState::Done;
        Poll::Ready(outcome.and_then(|payload| (this.map)(payload)))
    }
}

impl<T> Drop for ApiCall<T> {
    fn drop(&mut self) {
        if let CallState::Waiting { id, client, .. } = &self.state
            && let Some(client) = client.upgrade()
        {
            client.settle(
                id,
                Err(ErrorDto::from_app_error(&AppError::cancelled())),
                true,
            );
        }
    }
}

/// The payloads of one event ([`ApiClient::subscribe`]); dropping it unsubscribes.
pub struct EventStream<T> {
    rx: Pin<Box<async_channel::Receiver<T>>>,
    _release: Release,
}

impl<T> fmt::Debug for EventStream<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventStream")
            .field("queued", &self.rx.len())
            .finish_non_exhaustive()
    }
}

impl<T> Stream for EventStream<T> {
    type Item = T;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        self.get_mut().rx.as_mut().poll_next(cx)
    }
}
