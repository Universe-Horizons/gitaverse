//! Method groups (Registry pattern): the unit in which methods and events are registered on
//! the `ApiServer`. Port of `packages/api/src/method-group.ts`.
//!
//! A group is built with typed handlers ([`MethodGroupBuilder::method`]) and stores them
//! erased by their TS name ([`MethodSpec`]): the server decodes and validates the parameters
//! ([`decode_params`](crate::decode_params)), runs the handler with a [`RequestContext`] and
//! sends the result back as a typed [`Payload`].

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, Priority, Release, Result};

use crate::envelope::Payload;
use crate::method::{Event, Method};
use crate::validate::{Issue, decode_params, decode_payload};

/// Largest `graph.rows` window the schemas accept (TS `maxWindowRowsLimit`).
pub const MAX_WINDOW_ROWS_LIMIT: u32 = 1000;

/// Runs a future in the background on the host's executor (the shape of
/// `gitaverse_git_remote::TaskSpawner`; the host passes one value for both). Library code never
/// spawns on a global executor (rust-coding-standards.md §9); the server and client get this.
pub type Spawner = Arc<dyn Fn(BoxFuture<'static, ()>) + Send + Sync>;

/// Server limits (TS `ApiLimits`; architecture.md §9.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiLimits {
    /// Largest `graph.rows` window (at most [`MAX_WINDOW_ROWS_LIMIT`]).
    pub max_window_rows: u32,
    /// Minimum spacing of `graph.progress` events per handle.
    pub progress_throttle: Duration,
    /// Window in which `repo.changed` events of one repository are merged.
    pub changed_coalesce: Duration,
}

impl Default for ApiLimits {
    /// The limits of the plan (TS `defaultApiLimits`: 1000 rows, 100 ms, 50 ms).
    fn default() -> Self {
        Self {
            max_window_rows: MAX_WINDOW_ROWS_LIMIT,
            progress_throttle: Duration::from_millis(100),
            changed_coalesce: Duration::from_millis(50),
        }
    }
}

/// Who receives an event: every connection (no repository) or the connections watching
/// `repo_id` (TS `EventScope`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventScope {
    /// The repository whose watchers receive the event.
    pub repo_id: Option<String>,
}

impl EventScope {
    /// Every connection.
    pub fn all() -> Self {
        Self::default()
    }

    /// The connections watching `repo_id`.
    pub fn repo(repo_id: impl Into<String>) -> Self {
        Self {
            repo_id: Some(repo_id.into()),
        }
    }
}

/// What publishes events: implemented by the `ApiServer` (validates, shapes and fans out;
/// never fails).
pub trait EventEmitter: Send + Sync {
    /// Publishes `payload` as `event` to `scope`.
    fn emit_payload(&self, event: &str, payload: Payload, scope: EventScope);
}

/// Where groups publish events (TS `EventSink`). Cheap to clone.
#[derive(Clone)]
pub struct EventSink(Arc<dyn EventEmitter>);

impl EventSink {
    /// A sink over `emitter`.
    pub fn new(emitter: Arc<dyn EventEmitter>) -> Self {
        Self(emitter)
    }

    /// A sink that drops every event (unit tests of a group without a server).
    pub fn discard() -> Self {
        struct Discard;
        impl EventEmitter for Discard {
            fn emit_payload(&self, _event: &str, _payload: Payload, _scope: EventScope) {}
        }
        Self(Arc::new(Discard))
    }

    /// Publishes a typed event.
    pub fn emit<E: Event>(&self, payload: E::Payload, scope: EventScope) {
        self.0.emit_payload(E::NAME, Payload::value(payload), scope);
    }

    /// Publishes an event by name (bridges that forward payloads they do not type).
    pub fn emit_payload(&self, event: &str, payload: Payload, scope: EventScope) {
        self.0.emit_payload(event, payload, scope);
    }
}

impl fmt::Debug for EventSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EventSink")
    }
}

/// The connection a request arrived on, for repository event scoping (TS
/// `watchRepo`/`unwatchRepo`). Implemented by the server.
pub trait ConnectionScope: Send + Sync {
    /// Subscribes the connection to events scoped to `repo_id`.
    fn watch_repo(&self, repo_id: &str);
    /// Reverses [`watch_repo`](Self::watch_repo).
    fn unwatch_repo(&self, repo_id: &str);
}

/// The parts of a [`RequestContext`] (built by the server, or by a group's unit tests).
pub struct RequestParts {
    /// Cancellation (cancel frame, disconnect, deadline, shutdown), priority and correlation id.
    pub options: CallOptions,
    /// The server's limits.
    pub limits: ApiLimits,
    /// Where events go.
    pub sink: EventSink,
    /// The calling connection; `None` for requests dispatched without one.
    pub connection: Option<Arc<dyn ConnectionScope>>,
}

struct ContextInner {
    options: CallOptions,
    correlation_id: String,
    priority: Priority,
    limits: ApiLimits,
    sink: EventSink,
    connection: Option<Arc<dyn ConnectionScope>>,
}

/// What a handler gets besides its parameters (TS `RequestContext`). Cheap to clone, so the
/// handler's future can own it. Log records go through `tracing`: the server runs each handler
/// inside a span with `correlation_id` and `method` (TS `ctx.logger`).
#[derive(Clone)]
pub struct RequestContext(Arc<ContextInner>);

impl RequestContext {
    /// A context from its parts. A missing priority is `interactive` and a missing correlation
    /// id is empty (the server always sets one).
    pub fn new(parts: RequestParts) -> Self {
        let RequestParts {
            mut options,
            limits,
            sink,
            connection,
        } = parts;
        let priority = *options.priority.get_or_insert(Priority::Interactive);
        let correlation_id = options.correlation_id.clone().unwrap_or_default();
        Self(Arc::new(ContextInner {
            options,
            correlation_id,
            priority,
            limits,
            sink,
            connection,
        }))
    }

    /// Cancelled on a cancel frame, client disconnect, deadline (`Timeout`) or server dispose.
    pub fn cancel(&self) -> &CancellationToken {
        &self.0.options.cancel
    }

    /// The options to hand to services (TS `ctx.options`).
    pub fn options(&self) -> &CallOptions {
        &self.0.options
    }

    /// The request's correlation id.
    pub fn correlation_id(&self) -> &str {
        &self.0.correlation_id
    }

    /// The request's priority.
    pub fn priority(&self) -> Priority {
        self.0.priority
    }

    /// The server's limits.
    pub fn limits(&self) -> &ApiLimits {
        &self.0.limits
    }

    /// Where events go (the same sink as the group's `start`).
    pub fn sink(&self) -> &EventSink {
        &self.0.sink
    }

    /// Publishes a typed event through the server (TS `ctx.emit`).
    pub fn emit<E: Event>(&self, payload: E::Payload, scope: EventScope) {
        self.0.sink.emit::<E>(payload, scope);
    }

    /// Subscribes the calling connection to events scoped to `repo_id` (`repos.open`). No-op
    /// without a connection.
    pub fn watch_repo(&self, repo_id: &str) {
        if let Some(c) = &self.0.connection {
            c.watch_repo(repo_id);
        }
    }

    /// Reverses [`watch_repo`](Self::watch_repo).
    pub fn unwatch_repo(&self, repo_id: &str) {
        if let Some(c) = &self.0.connection {
            c.unwatch_repo(repo_id);
        }
    }
}

impl fmt::Debug for RequestContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestContext")
            .field("correlation_id", &self.0.correlation_id)
            .field("priority", &self.0.priority)
            .finish_non_exhaustive()
    }
}

/// The future of a running handler, with its result as a typed payload.
type Running = BoxFuture<'static, Result<Payload>>;

trait ErasedHandler: Send + Sync {
    fn invoke(
        &self,
        ctx: RequestContext,
        params: Payload,
    ) -> std::result::Result<Running, Vec<Issue>>;
}

struct Typed<M, F> {
    handler: F,
    _method: std::marker::PhantomData<fn() -> M>,
}

impl<M, F, Fut> ErasedHandler for Typed<M, F>
where
    M: Method,
    F: Fn(RequestContext, M::Params) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<M::Result>> + Send + 'static,
{
    fn invoke(
        &self,
        ctx: RequestContext,
        params: Payload,
    ) -> std::result::Result<Running, Vec<Issue>> {
        let params: M::Params = decode_params(params)?;
        let running = (self.handler)(ctx, params);
        Ok(Box::pin(async move { running.await.map(Payload::value) }))
    }
}

/// One registered method: its TS name and its erased handler (TS `MethodSpec`).
#[derive(Clone)]
pub struct MethodSpec {
    name: &'static str,
    handler: Arc<dyn ErasedHandler>,
}

impl MethodSpec {
    /// The wire name.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Decodes and validates `params` and starts the handler. The returned future is the
    /// handler's; dropping it cancels the work (the server races it with `ctx.cancel()`).
    ///
    /// # Errors
    ///
    /// The validation issues; the server answers them with
    /// [`invalid_params`](crate::invalid_params).
    pub fn invoke(
        &self,
        ctx: RequestContext,
        params: Payload,
    ) -> std::result::Result<BoxFuture<'static, Result<Payload>>, Vec<Issue>> {
        self.handler.invoke(ctx, params)
    }
}

impl fmt::Debug for MethodSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("MethodSpec").field(&self.name).finish()
    }
}

type Normalize = fn(Payload) -> std::result::Result<Payload, Vec<Issue>>;

fn normalize<E: Event>(payload: Payload) -> std::result::Result<Payload, Vec<Issue>> {
    // A typed payload of the right type is kept as it is (shared, never copied).
    if let Payload::Value(v) = &payload
        && Arc::clone(v).into_any().downcast::<E::Payload>().is_ok()
    {
        return Ok(payload);
    }
    decode_payload::<E::Payload>(payload).map(Payload::value)
}

/// One registered event: its TS name and a decoder that turns any payload of it into the typed
/// value (JSON from a bridge, or a typed value of the wrong type, is checked here).
#[derive(Clone)]
pub struct EventSpec {
    name: &'static str,
    normalize: Normalize,
}

impl EventSpec {
    /// The spec of `E`.
    pub fn of<E: Event>() -> Self {
        Self {
            name: E::NAME,
            normalize: normalize::<E>,
        }
    }

    /// The wire name.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// `payload` as a typed value of the event's payload type.
    ///
    /// # Errors
    ///
    /// The structural issue when the payload does not fit (the server drops and logs it).
    pub fn normalize(&self, payload: Payload) -> std::result::Result<Payload, Vec<Issue>> {
        (self.normalize)(payload)
    }
}

impl fmt::Debug for EventSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("EventSpec").field(&self.name).finish()
    }
}

/// Called once by the server that registers the group, to bridge service events into the sink;
/// the returned guard is released when the server is disposed (TS `start(sink): Release`).
pub type StartFn = Box<dyn FnOnce(EventSink) -> Release + Send>;

/// Long-running work of a group (Rust addition): the server spawns it on the host's spawner
/// when it registers the group, with a token it cancels on dispose. Groups never spawn
/// themselves (rust-coding-standards.md §14.2); a group that creates a service with a
/// `run(cancel)` loop (the read group's own `CommitGraphService`) hands it over here.
pub type TaskFn = Box<dyn FnOnce(CancellationToken) -> BoxFuture<'static, ()> + Send>;

/// A named set of methods and events (TS `MethodGroup`).
pub struct MethodGroup {
    name: &'static str,
    methods: Vec<MethodSpec>,
    events: Vec<EventSpec>,
    start: Option<StartFn>,
    tasks: Vec<TaskFn>,
}

impl MethodGroup {
    /// A builder for the group `name` (`"read"`, `"local"`, ...).
    pub fn builder(name: &'static str) -> MethodGroupBuilder {
        MethodGroupBuilder(Self {
            name,
            methods: Vec::new(),
            events: Vec::new(),
            start: None,
            tasks: Vec::new(),
        })
    }

    /// The group's name.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The methods, in registration order.
    pub fn methods(&self) -> &[MethodSpec] {
        &self.methods
    }

    /// The events, in registration order.
    pub fn events(&self) -> &[EventSpec] {
        &self.events
    }

    /// The method names, in registration order (TS `xMethodNames`).
    pub fn method_names(&self) -> Vec<&'static str> {
        self.methods.iter().map(MethodSpec::name).collect()
    }

    /// The event names, in registration order (TS `xEventNames`).
    pub fn event_names(&self) -> Vec<&'static str> {
        self.events.iter().map(EventSpec::name).collect()
    }

    /// Takes the start hook (the server calls it once).
    pub fn take_start(&mut self) -> Option<StartFn> {
        self.start.take()
    }

    /// Takes the background tasks (the server spawns each once).
    pub fn take_tasks(&mut self) -> Vec<TaskFn> {
        std::mem::take(&mut self.tasks)
    }
}

impl fmt::Debug for MethodGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MethodGroup")
            .field("name", &self.name)
            .field("methods", &self.method_names())
            .field("events", &self.event_names())
            .finish_non_exhaustive()
    }
}

/// Builds a [`MethodGroup`] (TS `defineMethod` plus the group literal).
#[must_use]
pub struct MethodGroupBuilder(MethodGroup);

impl MethodGroupBuilder {
    /// Registers the handler of `M`. The server validates the parameters before calling it.
    /// A name registered twice (here or in another group) is a composition defect the server
    /// reports when it is built.
    pub fn method<M, F, Fut>(mut self, handler: F) -> Self
    where
        M: Method,
        F: Fn(RequestContext, M::Params) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<M::Result>> + Send + 'static,
    {
        self.0.methods.push(MethodSpec {
            name: M::NAME,
            handler: Arc::new(Typed::<M, F> {
                handler,
                _method: std::marker::PhantomData,
            }),
        });
        self
    }

    /// Registers the event `E`.
    pub fn event<E: Event>(mut self) -> Self {
        self.0.events.push(EventSpec::of::<E>());
        self
    }

    /// Sets the start hook (TS `start(sink)`).
    pub fn on_start(mut self, start: impl FnOnce(EventSink) -> Release + Send + 'static) -> Self {
        self.0.start = Some(Box::new(start));
        self
    }

    /// Adds long-running work the server spawns when it registers the group (see [`TaskFn`]).
    pub fn task<F, Fut>(mut self, task: F) -> Self
    where
        F: FnOnce(CancellationToken) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.0
            .tasks
            .push(Box::new(move |cancel| Box::pin(task(cancel))));
        self
    }

    /// The group.
    pub fn build(self) -> MethodGroup {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use gitaverse_kernel::{AppError, ErrorCode};
    use serde::{Deserialize, Serialize};

    use super::*;
    use crate::validate::{IssueCode, Issues, Validate};
    use crate::{api_event, api_method};

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct EchoParams {
        value: String,
    }

    impl Validate for EchoParams {
        fn validate(&self, issues: &mut Issues) {
            issues.field("value", |i| {
                i.check(!self.value.is_empty(), IssueCode::TooSmall, "empty");
            });
        }
    }

    api_method! {
        Echo = "test.echo" (EchoParams) -> String;
        Fail = "test.fail" (crate::NoParams) -> u32;
    }
    api_event! {
        Said = "test.said" (String);
    }

    #[derive(Default)]
    struct Recorder(Mutex<Vec<(String, Option<String>)>>);

    impl EventEmitter for Recorder {
        fn emit_payload(&self, event: &str, _payload: Payload, scope: EventScope) {
            self.0
                .lock()
                .unwrap()
                .push((event.to_owned(), scope.repo_id));
        }
    }

    fn group() -> MethodGroup {
        MethodGroup::builder("test")
            .method::<Echo, _, _>(|ctx, p| async move {
                ctx.emit::<Said>(p.value.clone(), EventScope::repo("r1"));
                Ok(p.value)
            })
            .method::<Fail, _, _>(|_ctx, _p| async {
                Err(AppError::new(
                    ErrorCode::Conflict,
                    gitaverse_kernel::Message::new("k", "f"),
                ))
            })
            .event::<Said>()
            .on_start(|_sink| Release::noop())
            .build()
    }

    fn ctx(sink: EventSink) -> RequestContext {
        RequestContext::new(RequestParts {
            options: CallOptions::default(),
            limits: ApiLimits::default(),
            sink,
            connection: None,
        })
    }

    #[test]
    fn typed_handlers_run_erased_and_validate_their_parameters() {
        let mut g = group();
        assert_eq!(g.name(), "test");
        assert_eq!(g.method_names(), ["test.echo", "test.fail"]);
        assert_eq!(g.event_names(), ["test.said"]);
        assert!(g.take_start().is_some());
        assert!(g.take_start().is_none());
        let recorder = Arc::new(Recorder::default());
        let sink = EventSink::new(recorder.clone());
        let echo = &g.methods()[0];
        let params = Payload::Json(serde_json::json!({ "value": "hi" }));
        let answer = smol::block_on(echo.invoke(ctx(sink.clone()), params).unwrap()).unwrap();
        assert_eq!(answer.downcast::<String>().unwrap(), "hi");
        assert_eq!(
            recorder.0.lock().unwrap().as_slice(),
            [("test.said".to_owned(), Some("r1".to_owned()))]
        );
        let issues = echo
            .invoke(
                ctx(sink.clone()),
                Payload::value(EchoParams {
                    value: String::new(),
                }),
            )
            .err()
            .unwrap();
        assert_eq!(issues[0].path, "value");
        let failed = smol::block_on(
            g.methods()[1]
                .invoke(ctx(sink), Payload::value(crate::NoParams {}))
                .unwrap(),
        );
        assert_eq!(failed.unwrap_err().code(), ErrorCode::Conflict);
    }

    #[test]
    fn contexts_default_to_interactive_and_events_normalise_json() {
        let c = ctx(EventSink::discard());
        assert_eq!(c.priority(), Priority::Interactive);
        assert_eq!(c.correlation_id(), "");
        assert_eq!(c.limits().max_window_rows, 1000);
        c.watch_repo("r");
        c.unwatch_repo("r");
        let said = EventSpec::of::<Said>();
        let typed = said
            .normalize(Payload::Json(serde_json::json!("x")))
            .unwrap();
        assert_eq!(typed.downcast::<String>().unwrap(), "x");
        assert!(said.normalize(Payload::Json(serde_json::json!(1))).is_err());
    }
}
