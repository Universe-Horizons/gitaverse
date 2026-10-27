//! `ApiServer` (Facade over the method groups): decodes and validates requests, runs handlers
//! with a per-request cancellation token, maps every outcome to an envelope (errors redacted),
//! and fans events out to the attached connections after throttling and coalescing. Port of
//! `packages/api/src/server.ts` (rust-coding-standards.md §14.5).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use futures_lite::FutureExt as _;
use gitaverse_domain::{CHANGE_AREAS, ChangeArea, Generations};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, LinkedToken, Message, Priority, Release,
    Result, TimeoutToken, TimerSource,
};
use tracing::Instrument as _;

use crate::envelope::{Envelope, Payload, RequestMeta};
use crate::error_dto::ErrorDto;
use crate::event_shaper::{EventPolicy, EventShaper};
use crate::method::Event;
use crate::method_group::{
    ApiLimits, ConnectionScope, EventEmitter, EventScope, EventSink, EventSpec,
    MAX_WINDOW_ROWS_LIMIT, MethodGroup, MethodSpec, RequestContext, RequestParts, Spawner,
};
use crate::transport::Transport;
use crate::validate::invalid_params;

/// Collaborators of [`ApiServer`] (TS `ApiServerDeps`; the logger is `tracing`).
pub struct ApiServerDeps {
    /// The method groups, registered in this order.
    pub groups: Vec<MethodGroup>,
    /// Deadlines (`meta.timeoutMs`) and event shaping.
    pub clock: Arc<dyn TimerSource>,
    /// Rows window, event throttling and coalescing.
    pub limits: ApiLimits,
    /// The host's executor: connection readers, requests and the groups' background tasks.
    pub spawn: Spawner,
}

impl fmt::Debug for ApiServerDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiServerDeps")
            .field("groups", &self.groups)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

/// Options of [`ApiServer::dispatch`] (TS `DispatchOptions`).
#[derive(Debug, Clone, Default)]
pub struct DispatchOptions {
    /// Cancels the request (answered with its reason, `Cancelled` or `Timeout`).
    pub cancel: Option<CancellationToken>,
}

struct Connection {
    id: String,
    transport: Arc<dyn Transport>,
    watched: Mutex<HashSet<String>>,
    inflight: Mutex<HashMap<String, CancellationToken>>,
    closed: AtomicBool,
    /// Stops the reader task (release, close, dispose).
    stop: CancellationToken,
    registration: Mutex<Option<Release>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ConnectionScope for Connection {
    fn watch_repo(&self, repo_id: &str) {
        if !self.closed.load(Ordering::SeqCst) {
            lock(&self.watched).insert(repo_id.to_owned());
        }
    }

    fn unwatch_repo(&self, repo_id: &str) {
        lock(&self.watched).remove(repo_id);
    }
}

#[derive(Default)]
struct ServerState {
    connections: Vec<Arc<Connection>>,
    next_connection: u64,
    disposed: bool,
    group_releases: Vec<Release>,
}

struct ServerInner {
    methods: HashMap<&'static str, MethodSpec>,
    events: HashMap<&'static str, EventSpec>,
    clock: Arc<dyn TimerSource>,
    limits: ApiLimits,
    spawn: Spawner,
    shaper: EventShaper,
    shutdown: CancellationToken,
    sink: EventSink,
    state: Mutex<ServerState>,
    disposed: AtomicBool,
}

/// The API server (TS `ApiServer`). Groups are registered at construction (a method or event
/// name registered twice is a composition defect: [`new`](Self::new) fails); `attach` serves
/// transports; `dispose` cancels in-flight requests, closes transports and stops the groups.
/// Cheap to clone (clones share the server).
#[derive(Clone)]
pub struct ApiServer {
    inner: Arc<ServerInner>,
}

impl fmt::Debug for ApiServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiServer")
            .field("methods", &self.inner.methods.len())
            .field("events", &self.inner.events.len())
            .field("connections", &self.connection_count())
            .finish_non_exhaustive()
    }
}

fn api_error(code: ErrorCode, key: &'static str, fallback: &'static str) -> AppError {
    AppError::new(code, Message::new(key, fallback))
}

fn disposed_error() -> AppError {
    api_error(
        ErrorCode::Cancelled,
        "error.api.disposed",
        "The API server is shutting down.",
    )
}

fn internal_error() -> AppError {
    api_error(ErrorCode::Internal, "error.api.internal", "Internal error.")
}

fn composition_error(text: String) -> AppError {
    AppError::new(
        ErrorCode::Internal,
        Message::new(
            "error.api.composition",
            "Invalid API composition: {reason}.",
        )
        .with_param("reason", text.clone()),
    )
    .with_detail("reason", text)
}

fn error_envelope(id: &str, error: &AppError) -> Envelope {
    Envelope::Error {
        id: id.to_owned(),
        error: ErrorDto::from_app_error(error),
    }
}

/// The value of field `name` of an event payload (typed `T` in process, JSON otherwise).
fn payload_field<T: 'static + Send + Sync>(
    payload: &Payload,
    typed: impl Fn(&T) -> serde_json::Value,
    name: &str,
) -> serde_json::Value {
    if let Payload::Value(v) = payload
        && let Ok(t) = Arc::clone(v).into_any().downcast::<T>()
    {
        return typed(&t);
    }
    payload
        .to_json()
        .ok()
        .and_then(|v| v.get(name).cloned())
        .unwrap_or(serde_json::Value::Null)
}

fn key_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => "undefined".to_owned(),
        other => other.to_string(),
    }
}

/// Merges two `repo.changed` payloads (TS `mergeChanged`): areas united in `changeAreas`
/// order, generations by maximum, the newer repository id and cause.
fn merge_changed(older: &Payload, newer: &Payload) -> Payload {
    use crate::schemas::RepoChangedPayload;
    let decode = |p: &Payload| crate::validate::decode_payload::<RepoChangedPayload>(p.clone());
    let (Ok(a), Ok(b)) = (decode(older), decode(newer)) else {
        return newer.clone();
    };
    let areas: Vec<ChangeArea> = CHANGE_AREAS
        .into_iter()
        .filter(|x| a.areas.contains(x) || b.areas.contains(x))
        .collect();
    let mut generations = Generations::zero();
    for area in CHANGE_AREAS {
        *generations.get_mut(area) = a.generations.get(area).max(b.generations.get(area));
    }
    Payload::value(RepoChangedPayload {
        repo_id: b.repo_id,
        areas,
        generations,
        cause: b.cause,
    })
}

fn policies(limits: &ApiLimits) -> HashMap<String, EventPolicy> {
    use crate::schemas::{GraphProgressPayload, RepoChangedPayload};
    let mut out = HashMap::new();
    out.insert(
        "repo.changed".to_owned(),
        EventPolicy::Coalesce {
            window: limits.changed_coalesce,
            key: Arc::new(|p| {
                key_text(&payload_field::<RepoChangedPayload>(
                    p,
                    |t| t.repo_id.clone().into(),
                    "repoId",
                ))
            }),
            merge: Arc::new(merge_changed),
        },
    );
    out.insert(
        "graph.progress".to_owned(),
        EventPolicy::Throttle {
            window: limits.progress_throttle,
            key: Arc::new(|p| {
                key_text(&payload_field::<GraphProgressPayload>(
                    p,
                    |t| t.handle.clone().into(),
                    "handle",
                ))
            }),
            flush_now: Arc::new(|p| {
                payload_field::<GraphProgressPayload>(p, |t| t.complete.into(), "complete")
                    == serde_json::Value::Bool(true)
            }),
        },
    );
    out
}

/// Publishes events through a server without owning it (groups hold the sink).
struct ServerEmitter(Weak<ServerInner>);

impl EventEmitter for ServerEmitter {
    fn emit_payload(&self, event: &str, payload: Payload, scope: EventScope) {
        if let Some(inner) = self.0.upgrade() {
            inner.emit(event, payload, scope);
        }
    }
}

/// A validated request, ready to run.
struct Prepared {
    id: String,
    method: &'static str,
    ctx: RequestContext,
    running: gitaverse_kernel::BoxFuture<'static, Result<Payload>>,
    /// The request's own token (cancel frame, closed connection); kept for the in-flight map.
    own: CancellationToken,
    _linked: LinkedToken,
    _deadline: Option<TimeoutToken>,
}

impl ApiServer {
    /// A server with `deps.groups` registered in order; each group's start hook is called once
    /// and its background tasks are spawned.
    ///
    /// # Errors
    ///
    /// `Internal` for a composition defect (TS invariant): a method or event registered twice
    /// (the message names it), or `limits.max_window_rows` outside `1..=1000`.
    pub fn new(deps: ApiServerDeps) -> Result<Self> {
        let ApiServerDeps {
            mut groups,
            clock,
            limits,
            spawn,
        } = deps;
        if !(1..=MAX_WINDOW_ROWS_LIMIT).contains(&limits.max_window_rows) {
            return Err(composition_error(format!(
                "maxWindowRows must be an integer in 1..{MAX_WINDOW_ROWS_LIMIT}"
            )));
        }
        let mut methods: HashMap<&'static str, MethodSpec> = HashMap::new();
        let mut owners: HashMap<&'static str, &'static str> = HashMap::new();
        let mut events: HashMap<&'static str, EventSpec> = HashMap::new();
        for group in &groups {
            for spec in group.methods() {
                if let Some(existing) = owners.get(spec.name()) {
                    return Err(composition_error(format!(
                        "method {} registered by both {existing} and {}",
                        spec.name(),
                        group.name()
                    )));
                }
                owners.insert(spec.name(), group.name());
                methods.insert(spec.name(), spec.clone());
            }
            for spec in group.events() {
                if events.contains_key(spec.name()) {
                    return Err(composition_error(format!(
                        "event {} registered twice (group {})",
                        spec.name(),
                        group.name()
                    )));
                }
                events.insert(spec.name(), spec.clone());
            }
        }
        let inner = Arc::new_cyclic(|weak: &Weak<ServerInner>| {
            let deliver_to = weak.clone();
            let shaper = EventShaper::new(
                Arc::clone(&clock),
                Arc::new(move |event, payload, scope| {
                    if let Some(inner) = deliver_to.upgrade() {
                        inner.deliver(event, payload, &scope);
                    }
                }),
                policies(&limits),
            );
            ServerInner {
                methods,
                events,
                clock,
                limits,
                spawn,
                shaper,
                shutdown: CancellationToken::new(),
                sink: EventSink::new(Arc::new(ServerEmitter(weak.clone()))),
                state: Mutex::new(ServerState::default()),
                disposed: AtomicBool::new(false),
            }
        });
        for group in &mut groups {
            if let Some(start) = group.take_start() {
                let release = start(inner.sink.clone());
                lock(&inner.state).group_releases.push(release);
            }
            for task in group.take_tasks() {
                let cancel = inner.shutdown.child();
                let token = cancel.token().clone();
                (inner.spawn)(Box::pin(async move {
                    let _link = cancel;
                    task(token).await;
                }));
            }
        }
        Ok(Self { inner })
    }

    /// Registered method names, sorted (diagnostics).
    pub fn method_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.inner.methods.keys().map(|k| (*k).to_owned()).collect();
        names.sort();
        names
    }

    /// Registered event names, sorted (diagnostics).
    pub fn event_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.inner.events.keys().map(|k| (*k).to_owned()).collect();
        names.sort();
        names
    }

    /// Number of attached connections.
    pub fn connection_count(&self) -> usize {
        lock(&self.inner.state).connections.len()
    }

    /// The server's limits.
    pub fn limits(&self) -> &ApiLimits {
        &self.inner.limits
    }

    /// Where groups (and hosts) publish events: the same sink the start hooks get.
    pub fn sink(&self) -> EventSink {
        self.inner.sink.clone()
    }

    /// Serves requests arriving on `transport` and sends it the events it is entitled to (every
    /// unscoped event, and the events of the repositories this connection opened).
    ///
    /// Releasing the returned handle stops serving (in-flight requests are cancelled) without
    /// closing the transport; a transport that closes is released the same way. Keep the handle
    /// for the connection's lifetime, or `detach()` it. After [`dispose`](Self::dispose) the
    /// transport is closed at once.
    pub fn attach(&self, transport: Arc<dyn Transport>) -> Release {
        let inner = &self.inner;
        let conn = {
            let mut st = lock(&inner.state);
            if st.disposed {
                drop(st);
                transport.close();
                return Release::noop();
            }
            st.next_connection += 1;
            let conn = Arc::new(Connection {
                id: format!("c{}", st.next_connection),
                transport,
                watched: Mutex::default(),
                inflight: Mutex::default(),
                closed: AtomicBool::new(false),
                stop: CancellationToken::new(),
                registration: Mutex::new(None),
            });
            st.connections.push(Arc::clone(&conn));
            conn
        };
        let (weak_inner, weak_conn) = (Arc::downgrade(inner), Arc::downgrade(&conn));
        let registration = conn.transport.on_close(Box::new(move || {
            if let (Some(inner), Some(conn)) = (weak_inner.upgrade(), weak_conn.upgrade()) {
                inner.drop_connection(&conn);
            }
        }));
        if conn.closed.load(Ordering::SeqCst) {
            drop(registration);
        } else {
            *lock(&conn.registration) = Some(registration);
        }
        let reader_inner = Arc::clone(inner);
        let reader_conn = Arc::clone(&conn);
        (inner.spawn)(Box::pin(async move {
            reader_inner.read(&reader_conn).await;
        }));
        let (weak_inner, weak_conn) = (Arc::downgrade(inner), Arc::downgrade(&conn));
        Release::new(move || {
            if let (Some(inner), Some(conn)) = (weak_inner.upgrade(), weak_conn.upgrade()) {
                inner.drop_connection(&conn);
            }
        })
    }

    /// Runs one request and returns its answer (`response` or `error`; never fails). The
    /// request is cancelled by `o.cancel`, its `meta.timeoutMs` (`Timeout`) and server
    /// disposal; dropping the future cancels it too. The correlation id defaults to
    /// `direct:<id>`.
    pub async fn dispatch(&self, request: Envelope, o: &DispatchOptions) -> Envelope {
        match self.inner.prepare(request, o.cancel.as_ref(), None) {
            Ok(prepared) => self.inner.run(prepared).await,
            Err(answer) => *answer,
        }
    }

    /// Publishes an event to the attached connections (TS `emit`): normalised to its type
    /// (unknown events and payloads that do not fit are dropped and logged), shaped
    /// (`repo.changed` coalesced per repository, `graph.progress` throttled per handle), then
    /// sent to every connection when unscoped, or to the connections watching `scope.repo_id`.
    /// Never fails.
    pub fn emit(&self, event: &str, payload: Payload, scope: EventScope) {
        self.inner.emit(event, payload, scope);
    }

    /// Publishes a typed event (see [`emit`](Self::emit)).
    pub fn emit_event<E: Event>(&self, payload: E::Payload, scope: EventScope) {
        self.inner.emit(E::NAME, Payload::value(payload), scope);
    }

    /// Stops everything: in-flight requests are answered `Cancelled` (`error.api.disposed`),
    /// pending events dropped, connections released and their transports closed, then the
    /// groups stopped (start guards released in reverse order, background tasks cancelled).
    /// Idempotent; never fails.
    pub async fn dispose(&self) {
        let inner = &self.inner;
        let (connections, releases) = {
            let mut st = lock(&inner.state);
            if st.disposed {
                return;
            }
            st.disposed = true;
            inner.disposed.store(true, Ordering::SeqCst);
            (
                std::mem::take(&mut st.connections),
                std::mem::take(&mut st.group_releases),
            )
        };
        // No answer may go out on a connection being torn down.
        for conn in &connections {
            conn.closed.store(true, Ordering::SeqCst);
        }
        inner.shutdown.cancel_with(disposed_error());
        inner.shaper.dispose();
        for conn in &connections {
            ServerInner::release_connection(conn);
            conn.transport.close();
        }
        for release in releases.into_iter().rev() {
            release.release();
        }
        futures_lite::future::yield_now().await;
    }
}

impl ServerInner {
    fn is_disposed(&self) -> bool {
        self.disposed.load(Ordering::SeqCst)
    }

    async fn read(self: &Arc<Self>, conn: &Arc<Connection>) {
        loop {
            let stop = conn.stop.cancelled();
            let next = futures_lite::future::or(async { conn.transport.recv().await }, async {
                stop.await;
                None
            })
            .await;
            match next {
                Some(frame) => self.on_frame(conn, frame),
                None => break,
            }
        }
        if !conn.stop.is_cancelled() {
            // The transport closed (its reader saw the end): release the connection.
            self.drop_connection(conn);
        }
    }

    fn on_frame(self: &Arc<Self>, conn: &Arc<Connection>, frame: Envelope) {
        match frame {
            Envelope::Request { ref id, .. } => {
                if lock(&conn.inflight).contains_key(id) {
                    let error = AppError::new(
                        ErrorCode::InvalidArgument,
                        Message::new("error.api.duplicateId", "Request id {id} is in use.")
                            .with_param("id", id.clone()),
                    );
                    let answer = error_envelope(id, &error);
                    Self::send(conn, answer);
                    return;
                }
                match self.prepare(frame, None, Some(conn)) {
                    Err(answer) => Self::send(conn, *answer),
                    Ok(prepared) => {
                        lock(&conn.inflight).insert(prepared.id.clone(), prepared.own.clone());
                        let inner = Arc::clone(self);
                        let conn = Arc::clone(conn);
                        (self.spawn)(Box::pin(async move {
                            let id = prepared.id.clone();
                            let own = prepared.own.clone();
                            let answer = inner.run(prepared).await;
                            {
                                let mut inflight = lock(&conn.inflight);
                                if inflight.get(&id).is_some_and(|t| t.same_as(&own)) {
                                    inflight.remove(&id);
                                }
                            }
                            Self::send(&conn, answer);
                        }));
                    }
                }
            }
            Envelope::Cancel { id } => {
                // Unknown ids (already answered, never sent) are ignored.
                let token = lock(&conn.inflight).get(&id).cloned();
                if let Some(token) = token {
                    token.cancel();
                }
            }
            other @ (Envelope::Response { .. }
            | Envelope::Error { .. }
            | Envelope::Event { .. }) => {
                tracing::debug!(
                    component = "ApiServer",
                    kind = other.kind(),
                    connection = %conn.id,
                    "ignored frame from client"
                );
            }
        }
    }

    fn send(conn: &Connection, frame: Envelope) {
        if conn.closed.load(Ordering::SeqCst) {
            return;
        }
        let kind = frame.kind();
        let id = frame.id().map(str::to_owned);
        if let Err(e) = conn.transport.send(frame) {
            // A transport refuses frames it cannot encode or after its peer died: answer the
            // request with Internal when possible instead of leaving the client waiting.
            tracing::error!(
                component = "ApiServer",
                connection = %conn.id,
                kind,
                error = %e.message().fallback,
                "transport send failed"
            );
            if kind == "response"
                && let Some(id) = id
                && let Err(second) = conn.transport.send(error_envelope(&id, &internal_error()))
            {
                tracing::error!(
                    component = "ApiServer",
                    connection = %conn.id,
                    error = %second.message().fallback,
                    "transport unusable"
                );
            }
        }
    }

    /// Checks a request and builds its context and handler future; the error answer otherwise.
    fn prepare(
        &self,
        request: Envelope,
        outer: Option<&CancellationToken>,
        conn: Option<&Arc<Connection>>,
    ) -> std::result::Result<Prepared, Box<Envelope>> {
        let Envelope::Request {
            id,
            method,
            params,
            meta,
        } = request
        else {
            let id = request.id().unwrap_or_default().to_owned();
            return Err(Box::new(error_envelope(
                &id,
                &api_error(
                    ErrorCode::InvalidArgument,
                    "error.api.notRequest",
                    "Only requests can be dispatched.",
                ),
            )));
        };
        if self.is_disposed() {
            return Err(Box::new(error_envelope(&id, &disposed_error())));
        }
        let Some(spec) = self.methods.get(method.as_str()) else {
            let error = AppError::new(
                ErrorCode::NotFound,
                Message::new("error.api.unknownMethod", "Unknown method {method}.")
                    .with_param("method", method.clone()),
            );
            return Err(Box::new(error_envelope(&id, &error)));
        };
        let meta = meta.unwrap_or_else(RequestMeta::default);
        let own = CancellationToken::new();
        let deadline = meta
            .timeout_ms
            .map(|ms| CancellationToken::with_timeout(&*self.clock, Duration::from_millis(ms)));
        let mut sources: Vec<&CancellationToken> = vec![&own, &self.shutdown];
        if let Some(outer) = outer {
            sources.push(outer);
        }
        if let Some(deadline) = &deadline {
            sources.push(deadline.token());
        }
        let linked = CancellationToken::linked(&sources);
        let correlation_id = meta
            .correlation_id
            .clone()
            .unwrap_or_else(|| format!("{}:{id}", conn.map_or("direct", |c| c.id.as_str())));
        let priority = meta.priority.unwrap_or(Priority::Interactive);
        let ctx = RequestContext::new(RequestParts {
            options: CallOptions {
                cancel: linked.token().clone(),
                priority: Some(priority),
                timeout: None,
                correlation_id: Some(correlation_id),
            },
            limits: self.limits,
            sink: self.sink.clone(),
            connection: conn.map(|c| Arc::clone(c) as Arc<dyn ConnectionScope>),
        });
        let running = spec
            .invoke(ctx.clone(), params)
            .map_err(|issues| Box::new(error_envelope(&id, &invalid_params(&method, &issues))))?;
        Ok(Prepared {
            id,
            method: spec.name(),
            ctx,
            running,
            own,
            _linked: linked,
            _deadline: deadline,
        })
    }

    /// Runs the handler; a cancellation answers at once (the handler future is dropped, which
    /// is the counterpart of TS discarding the late result) and a panic is `Internal`.
    async fn run(&self, prepared: Prepared) -> Envelope {
        let Prepared {
            id,
            method,
            ctx,
            running,
            own,
            _linked,
            _deadline,
        } = prepared;
        let cancel = ctx.cancel().clone();
        if let Some(reason) = cancel.reason() {
            return error_envelope(&id, &reason);
        }
        let span = tracing::info_span!(
            "api.request",
            component = "ApiServer",
            correlation_id = %ctx.correlation_id(),
            method,
        );
        let cancelled = cancel.cancelled();
        // Panic boundary of the API server (rust-coding-standards.md §5.6).
        let handler = async move {
            match AssertUnwindSafe(running).catch_unwind().await {
                Ok(outcome) => outcome,
                Err(panic) => {
                    let text = panic
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_owned())
                        .or_else(|| panic.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "non-string panic".to_owned());
                    tracing::error!(error = %gitaverse_kernel::redact(&text), "handler defect");
                    Err(internal_error())
                }
            }
        };
        let outcome = futures_lite::future::or(async { Err(cancelled.await) }, handler)
            .instrument(span)
            .await;
        drop(ctx);
        drop(own);
        match outcome {
            Ok(result) => Envelope::Response { id, result },
            Err(error) => error_envelope(&id, &error),
        }
    }

    fn emit(&self, event: &str, payload: Payload, scope: EventScope) {
        if self.is_disposed() {
            return;
        }
        let Some(spec) = self.events.get(event) else {
            tracing::warn!(component = "ApiServer", event, "unknown event dropped");
            return;
        };
        match spec.normalize(payload) {
            Ok(payload) => self.shaper.push(spec.name(), payload, scope),
            Err(issues) => {
                let paths: Vec<String> = issues
                    .iter()
                    .take(crate::validate::MAX_ISSUES)
                    .map(|i| i.path.clone())
                    .collect();
                tracing::error!(
                    component = "ApiServer",
                    event,
                    issues = ?paths,
                    "invalid event payload dropped"
                );
            }
        }
    }

    fn deliver(&self, event: &str, payload: Payload, scope: &EventScope) {
        let connections: Vec<Arc<Connection>> = lock(&self.state).connections.clone();
        let frame = Envelope::Event {
            event: event.to_owned(),
            payload,
        };
        for conn in connections {
            if let Some(repo) = &scope.repo_id
                && !lock(&conn.watched).contains(repo)
            {
                continue;
            }
            Self::send(&conn, frame.clone());
        }
    }

    /// Releases a connection (release, transport closed): no more frames, in-flight requests
    /// cancelled. Idempotent.
    fn drop_connection(&self, conn: &Arc<Connection>) {
        if conn.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        lock(&self.state)
            .connections
            .retain(|c| !Arc::ptr_eq(c, conn));
        Self::release_connection(conn);
    }

    fn release_connection(conn: &Connection) {
        conn.stop.cancel();
        let registration = lock(&conn.registration).take();
        drop(registration);
        let inflight: Vec<CancellationToken> =
            lock(&conn.inflight).drain().map(|(_, t)| t).collect();
        for token in inflight {
            token.cancel();
        }
    }
}
