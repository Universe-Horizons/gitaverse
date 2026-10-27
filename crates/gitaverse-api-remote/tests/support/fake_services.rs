//! Port of `src/__fixtures__/fake-services.ts`: fake remote services for unit tests. Every
//! facade method records its call (the arguments as the JSON the TS fake saw: absent options
//! are left out) and answers what the test scripted, or a plausible default. Credentials use the
//! real `CredentialRequestFlow` (the correlation of requests and responses is part of what is
//! under test) and auto-fetch has a real event bus.

use std::any::Any;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gitaverse_api_remote::RemoteApiServices;
use gitaverse_application::{
    AutoFetchConfig, AutoFetchEvent, AutoFetchStatus, CloneCallOptions, CommandResult,
    CommitRequest, CompositeResult, CompositeStatus, CompositeStepOutcome, ConfigChange,
    CredentialRequestFlow, CredentialRequestFlowDeps, DeleteRemoteRefsRequest, FetchCallOptions,
    FetchOutcome, FetchRequest, GitProxyChange, GitProxyConfig, LsRemoteRequest, PreviousUrl,
    ProgressListener, PullRequest, PullResult, PullStatus, PullStrategyKind, PushForce,
    PushOutcome, PushParams, PushRefsOutcome, PushRequest, PushTagsRequest, PushUpstream,
    RemoteAddRequest, RemoteRemoveResult, RemoteSetUrlResult, RemovedRef, RemovedUpstream,
    RepositorySession, RunOptions, TagSelection,
};
use gitaverse_domain::{Oid, RepoPath};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, EventBus, Message, Result,
};
use gitaverse_ports::{
    ClockPort, CloneFilter, CloneKind, CloneOptions, CloneResult, ConfigScope, FetchRemotes,
    LeaseExpect, LfsStatus, LsRemoteResult, ProxySettings, PushRefStatus, PushRefUpdate, Remote,
    RemoteRef,
};
use serde_json::{Map, Value, json};

/// One recorded call.
#[derive(Debug, Clone)]
pub(crate) struct Call {
    /// `remotes.add`, `fetch.fetch`, ...
    pub(crate) method: String,
    /// The arguments as JSON (sessions as `{ "id": ... }`).
    pub(crate) args: Vec<Value>,
    /// The cancellation token the service got (TS `signal`).
    pub(crate) cancel: Option<CancellationToken>,
}

/// What a script gets.
pub(crate) struct ScriptCtx {
    /// The call's arguments as recorded.
    pub(crate) args: Vec<Value>,
    /// The token the service got.
    pub(crate) cancel: CancellationToken,
    /// The progress listener (fetch and clone).
    pub(crate) on_progress: Option<ProgressListener>,
}

type Script<T> = Arc<dyn Fn(ScriptCtx) -> BoxFuture<'static, Result<T>> + Send + Sync>;
type SyncScript<T> = Box<dyn Fn() -> T + Send + Sync>;

fn oid(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).expect("a test object id")
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The remote the fake lists by default (TS `sampleRemote`).
pub(crate) fn sample_remote() -> Remote {
    Remote {
        name: "origin".into(),
        fetch_url: Some("https://example.test/o/r.git".into()),
        push_urls: Vec::new(),
        fetch_refspecs: vec!["+refs/heads/*:refs/remotes/origin/*".into()],
        credentials_in_url: false,
    }
}

/// `CommandResult` with op id `op-1`.
pub(crate) fn done<V>(value: V, journal_entry_id: Option<&str>) -> CommandResult<V> {
    CommandResult {
        op_id: "op-1".into(),
        value,
        warnings: Vec::new(),
        journal_entry_id: journal_entry_id.map(str::to_owned),
    }
}

/// The default push outcome.
pub(crate) fn push_outcome() -> PushOutcome {
    PushOutcome {
        remote: "origin".into(),
        branch: "refs/heads/main".into(),
        remote_branch: "refs/heads/main".into(),
        updates: vec![PushRefUpdate {
            src: Some("refs/heads/main".into()),
            dst: "refs/heads/main".into(),
            status: PushRefStatus::FastForward,
            summary: "aaa..bbb".into(),
            rejection: None,
            reason: None,
        }],
        forced: false,
        upstream_set: false,
    }
}

fn session_json(s: &Arc<RepositorySession>) -> Value {
    json!({ "id": s.id.as_str() })
}

fn run_json(o: &RunOptions) -> Value {
    let mut m = Map::new();
    if let Some(id) = &o.op_id {
        m.insert("opId".into(), json!(id));
    }
    Value::Object(m)
}

fn insert_opt<T: serde::Serialize>(m: &mut Map<String, Value>, key: &str, v: Option<T>) {
    if let Some(v) = v {
        m.insert(key.into(), json!(v));
    }
}

fn insert_true(m: &mut Map<String, Value>, key: &str, v: bool) {
    if v {
        m.insert(key.into(), json!(true));
    }
}

fn remotes_json(r: &FetchRemotes) -> Value {
    match r {
        FetchRemotes::All => json!("all"),
        FetchRemotes::Names(n) => json!(n),
    }
}

/// The JSON the TS fake saw for a push request (`strip(...)`: unset options left out).
pub(crate) fn push_json(r: &PushRequest) -> Value {
    let mut m = Map::new();
    insert_opt(&mut m, "branch", r.branch.as_ref());
    if r.force == PushForce::Lease {
        m.insert("force".into(), json!("lease"));
    }
    match &r.expect {
        LeaseExpect::TrackingRef => {}
        LeaseExpect::Absent => {
            m.insert("expect".into(), Value::Null);
        }
        LeaseExpect::Oid(o) => {
            m.insert("expect".into(), json!(o.as_str()));
        }
    }
    match &r.set_upstream {
        PushUpstream::Keep => {}
        PushUpstream::Default => {
            m.insert("setUpstream".into(), json!(true));
        }
        PushUpstream::To { remote, branch } => {
            m.insert(
                "setUpstream".into(),
                json!({ "remote": remote, "branch": branch }),
            );
        }
    }
    insert_true(&mut m, "followTags", r.follow_tags);
    insert_true(&mut m, "noVerify", r.no_verify);
    Value::Object(m)
}

fn clone_json(o: &CloneOptions) -> Value {
    let mut m = Map::new();
    insert_opt(&mut m, "depth", o.depth);
    insert_opt(&mut m, "since", o.since);
    insert_true(&mut m, "singleBranch", o.single_branch);
    insert_opt(&mut m, "branch", o.branch.as_ref());
    if let Some(f) = o.filter {
        let v = match f {
            CloneFilter::BlobNone => json!("blob:none"),
            CloneFilter::TreeZero => json!("tree:0"),
            CloneFilter::BlobLimit { blob_limit_bytes } => {
                json!({ "blobLimitBytes": blob_limit_bytes })
            }
        };
        m.insert("filter".into(), v);
    }
    insert_opt(&mut m, "sparsePaths", o.sparse_paths.as_ref());
    insert_true(&mut m, "recurseSubmodules", o.recurse_submodules);
    insert_true(&mut m, "bare", o.bare);
    insert_true(&mut m, "noCheckout", o.no_checkout);
    insert_opt(&mut m, "origin", o.origin.as_ref());
    insert_true(&mut m, "noTags", o.no_tags);
    insert_true(&mut m, "lfsSkipSmudge", o.lfs_skip_smudge);
    Value::Object(m)
}

fn change_json(c: &ConfigChange) -> Option<Value> {
    match c {
        ConfigChange::Keep => None,
        ConfigChange::Unset => Some(Value::Null),
        ConfigChange::Set(s) => Some(json!(s)),
    }
}

/// The fakes and what they recorded (TS `FakeRemoteServices`).
pub(crate) struct FakeRemoteServices {
    calls: Mutex<Vec<Call>>,
    scripts: Mutex<HashMap<String, Box<dyn Any + Send + Sync>>>,
    failures: Mutex<HashMap<String, VecDeque<AppError>>>,
    holds: Mutex<HashMap<String, CancellationToken>>,
    proxy_current: Mutex<Option<SyncScript<Option<ProxySettings>>>>,
    proxy_configure: Mutex<Option<SyncScript<Result<()>>>>,
    auto_fetch_configure: Mutex<Option<SyncScript<Result<()>>>>,
    auto_fetch_status: Mutex<Option<SyncScript<Option<AutoFetchStatus>>>>,
    pauses: Mutex<BTreeSet<String>>,
    /// The real credential flow (timeout 60 s on the given clock).
    pub(crate) credentials: CredentialRequestFlow,
    /// The auto-fetch event bus.
    pub(crate) auto_fetch_events: EventBus<AutoFetchEvent>,
}

impl FakeRemoteServices {
    /// Builds the fakes on `clock` (TS `fakeRemoteServices`).
    pub(crate) fn new(clock: Arc<dyn ClockPort>) -> Self {
        Self {
            calls: Mutex::default(),
            scripts: Mutex::default(),
            failures: Mutex::default(),
            holds: Mutex::default(),
            proxy_current: Mutex::default(),
            proxy_configure: Mutex::default(),
            auto_fetch_configure: Mutex::default(),
            auto_fetch_status: Mutex::default(),
            pauses: Mutex::default(),
            credentials: CredentialRequestFlow::new(CredentialRequestFlowDeps {
                clock,
                store: None,
                timeout: Some(Duration::from_secs(60)),
            }),
            auto_fetch_events: EventBus::new(),
        }
    }

    /// Every call so far.
    pub(crate) fn calls(&self) -> Vec<Call> {
        lock(&self.calls).clone()
    }

    /// Calls of `method`.
    pub(crate) fn calls_to(&self, method: &str) -> Vec<Call> {
        lock(&self.calls)
            .iter()
            .filter(|c| c.method == method)
            .cloned()
            .collect()
    }

    /// Scripts the answer of `method` (`fetch.fetch`, `push.push`, ...); `T` is the service's
    /// value type.
    pub(crate) fn script<T, F, Fut>(&self, method: &str, f: F)
    where
        T: Send + 'static,
        F: Fn(ScriptCtx) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        let script: Script<T> = Arc::new(move |ctx| Box::pin(f(ctx)));
        lock(&self.scripts).insert(method.to_owned(), Box::new(script));
    }

    /// Scripts a fixed answer of `method`.
    pub(crate) fn script_value<T: Clone + Send + Sync + 'static>(&self, method: &str, value: T) {
        self.script(method, move |_| {
            let value = value.clone();
            async move { Ok(value) }
        });
    }

    /// Scripts a failure of every call of `method`.
    pub(crate) fn script_error<T: Send + 'static>(&self, method: &str, error: AppError) {
        self.script::<T, _, _>(method, move |_| {
            let error = error.clone();
            async move { Err(error) }
        });
    }

    /// Scripts `proxy.current`.
    pub(crate) fn script_proxy_current(
        &self,
        f: impl Fn() -> Option<ProxySettings> + Send + Sync + 'static,
    ) {
        *lock(&self.proxy_current) = Some(Box::new(f));
    }

    /// Scripts `proxy.configure`.
    pub(crate) fn script_proxy_configure(
        &self,
        f: impl Fn() -> Result<()> + Send + Sync + 'static,
    ) {
        *lock(&self.proxy_configure) = Some(Box::new(f));
    }

    /// Scripts `autoFetch.configure`.
    pub(crate) fn script_auto_fetch_configure(
        &self,
        f: impl Fn() -> Result<()> + Send + Sync + 'static,
    ) {
        *lock(&self.auto_fetch_configure) = Some(Box::new(f));
    }

    /// Scripts `autoFetch.status`.
    pub(crate) fn script_auto_fetch_status(
        &self,
        f: impl Fn() -> Option<AutoFetchStatus> + Send + Sync + 'static,
    ) {
        *lock(&self.auto_fetch_status) = Some(Box::new(f));
    }

    /// Makes the next call of `method` fail with `code` (message key `fake.<code>`).
    pub(crate) fn fail_next(&self, method: &str, code: ErrorCode) {
        let key: &'static str = match code {
            ErrorCode::AuthFailed => "fake.AuthFailed",
            ErrorCode::Cancelled => "fake.Cancelled",
            ErrorCode::NotFound => "fake.NotFound",
            _ => "fake.InvalidArgument",
        };
        lock(&self.failures)
            .entry(method.to_owned())
            .or_default()
            .push_back(AppError::new(code, Message::new(key, code.as_str())));
    }

    /// Delays the answer of `method` until the returned token is cancelled (TS `hold`).
    pub(crate) fn hold(&self, method: &str) -> CancellationToken {
        let gate = CancellationToken::new();
        lock(&self.holds).insert(method.to_owned(), gate.clone());
        gate
    }

    /// Active pauses.
    pub(crate) fn pauses(&self) -> Vec<String> {
        lock(&self.pauses).iter().cloned().collect()
    }

    fn record(&self, method: &str, args: Vec<Value>, cancel: Option<CancellationToken>) {
        lock(&self.calls).push(Call {
            method: method.to_owned(),
            args,
            cancel,
        });
    }

    /// Records, then answers: the held gate, a failure, the script, or `fallback`.
    async fn call<T: Send + 'static>(
        &self,
        method: &str,
        args: Vec<Value>,
        cancel: &CancellationToken,
        on_progress: Option<ProgressListener>,
        fallback: impl FnOnce() -> T,
    ) -> Result<T> {
        self.record(method, args.clone(), Some(cancel.clone()));
        let held = lock(&self.holds).get(method).cloned();
        if let Some(gate) = held {
            gate.cancelled().await;
            lock(&self.holds).remove(method);
        }
        let failure = lock(&self.failures)
            .get_mut(method)
            .and_then(VecDeque::pop_front);
        if let Some(e) = failure {
            return Err(e);
        }
        let script = lock(&self.scripts)
            .get(method)
            .and_then(|s| s.downcast_ref::<Script<T>>().cloned());
        if let Some(script) = script {
            return script(ScriptCtx {
                args,
                cancel: cancel.clone(),
                on_progress,
            })
            .await;
        }
        Ok(fallback())
    }
}

impl RemoteApiServices for FakeRemoteServices {
    fn remotes_list<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Remote>>> {
        Box::pin(self.call(
            "remotes.list",
            vec![session_json(session)],
            &o.cancel,
            None,
            || vec![sample_remote()],
        ))
    }

    fn remotes_add<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a RemoteAddRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<Remote>>> {
        let mut m = Map::new();
        m.insert("name".into(), json!(req.name));
        m.insert("url".into(), json!(req.url));
        insert_opt(&mut m, "noTags", req.no_tags);
        Box::pin(self.call(
            "remotes.add",
            vec![session_json(session), Value::Object(m), run_json(o)],
            &o.call.cancel,
            None,
            || done(sample_remote(), Some("j1")),
        ))
    }

    fn remotes_remove<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        name: &'a str,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<RemoteRemoveResult>>> {
        Box::pin(self.call(
            "remotes.remove",
            vec![session_json(session), json!(name), run_json(o)],
            &o.call.cancel,
            None,
            || {
                let r = sample_remote();
                done(
                    RemoteRemoveResult {
                        url: r.fetch_url.clone(),
                        remote: r,
                        push_url: None,
                        no_tags: false,
                        refs: vec![RemovedRef {
                            ref_name: "refs/remotes/origin/main".into(),
                            oid: "a".repeat(40),
                        }],
                        upstreams: vec![RemovedUpstream {
                            branch: "main".into(),
                            upstream: "origin/main".into(),
                        }],
                    },
                    Some("j2"),
                )
            },
        ))
    }

    fn remotes_rename<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        from: &'a str,
        to: &'a str,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<Remote>>> {
        Box::pin(self.call(
            "remotes.rename",
            vec![session_json(session), json!(from), json!(to), run_json(o)],
            &o.call.cancel,
            None,
            || {
                done(
                    Remote {
                        name: "up".into(),
                        ..sample_remote()
                    },
                    Some("j3"),
                )
            },
        ))
    }

    fn remotes_set_url<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        name: &'a str,
        url: &'a str,
        push: bool,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<RemoteSetUrlResult>>> {
        let push = if push {
            json!({ "push": true })
        } else {
            json!({})
        };
        Box::pin(self.call(
            "remotes.setUrl",
            vec![
                session_json(session),
                json!(name),
                json!(url),
                push,
                run_json(o),
            ],
            &o.call.cancel,
            None,
            || {
                done(
                    RemoteSetUrlResult {
                        remote: sample_remote(),
                        previous: PreviousUrl::Unset,
                    },
                    Some("j4"),
                )
            },
        ))
    }

    fn remotes_ls_remote<'a>(
        &'a self,
        session: Option<&'a Arc<RepositorySession>>,
        remote: &'a str,
        req: &'a LsRemoteRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LsRemoteResult>> {
        let mut m = Map::new();
        insert_opt(&mut m, "heads", req.heads);
        insert_opt(&mut m, "tags", req.tags);
        insert_opt(&mut m, "patterns", req.patterns.as_ref());
        Box::pin(self.call(
            "remotes.lsRemote",
            vec![
                session.map_or(Value::Null, session_json),
                json!(remote),
                Value::Object(m),
            ],
            &o.cancel,
            None,
            || LsRemoteResult {
                refs: vec![RemoteRef {
                    name: "refs/heads/main".into(),
                    oid: oid('a'),
                    peeled: None,
                    symref: None,
                }],
                head: Some("refs/heads/main".into()),
            },
        ))
    }

    fn fetch<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a FetchRequest,
        o: &'a FetchCallOptions,
    ) -> BoxFuture<'a, Result<FetchOutcome>> {
        let mut m = Map::new();
        if let Some(r) = &req.remotes {
            m.insert("remotes".into(), remotes_json(r));
        }
        insert_opt(&mut m, "prune", req.prune);
        insert_opt(&mut m, "pruneTags", req.prune_tags);
        insert_opt(&mut m, "tags", req.tags);
        insert_opt(&mut m, "depth", req.depth);
        insert_opt(&mut m, "unshallow", req.unshallow);
        let mut opts = match run_json(&o.network.run) {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        opts.insert("record".into(), json!(o.record));
        Box::pin(self.call(
            "fetch.fetch",
            vec![session_json(session), Value::Object(m), Value::Object(opts)],
            &o.network.run.call.cancel,
            o.network.on_progress.clone(),
            || FetchOutcome {
                remotes: FetchRemotes::All,
                updates: Vec::new(),
                journal_entry_id: None,
                warnings: Vec::new(),
            },
        ))
    }

    fn pull<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PullRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PullResult>>> {
        let mut m = Map::new();
        insert_opt(&mut m, "mode", req.mode);
        insert_opt(&mut m, "autostash", req.autostash);
        Box::pin(self.call(
            "pull.pull",
            vec![session_json(session), Value::Object(m), run_json(o)],
            &o.call.cancel,
            None,
            || {
                done(
                    PullResult {
                        branch: "refs/heads/main".into(),
                        upstream: "refs/remotes/origin/main".into(),
                        strategy: PullStrategyKind::FfOnly,
                        status: PullStatus::UpToDate,
                        before: oid('a'),
                        after: oid('a'),
                        fetched: Vec::new(),
                        conflicts: 0,
                        autostash: None,
                    },
                    Some("j5"),
                )
            },
        ))
    }

    fn push<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PushRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PushOutcome>>> {
        Box::pin(self.call(
            "push.push",
            vec![session_json(session), push_json(req), run_json(o)],
            &o.call.cancel,
            None,
            || done(push_outcome(), None),
        ))
    }

    fn push_tags<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PushTagsRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PushRefsOutcome>>> {
        let mut m = Map::new();
        insert_opt(&mut m, "remote", req.remote.as_ref());
        let tags = match &req.tags {
            TagSelection::All => json!("all"),
            TagSelection::Refs(t) => json!(t),
        };
        m.insert("tags".into(), tags);
        Box::pin(self.call(
            "push.pushTags",
            vec![session_json(session), Value::Object(m), run_json(o)],
            &o.call.cancel,
            None,
            || {
                done(
                    PushRefsOutcome {
                        remote: "origin".into(),
                        updates: Vec::new(),
                    },
                    None,
                )
            },
        ))
    }

    fn push_delete_remote_refs<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a DeleteRemoteRefsRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PushRefsOutcome>>> {
        let mut m = Map::new();
        m.insert("remote".into(), json!(req.remote));
        if !req.branches.is_empty() {
            m.insert("branches".into(), json!(req.branches));
        }
        if !req.tags.is_empty() {
            m.insert("tags".into(), json!(req.tags));
        }
        Box::pin(self.call(
            "push.deleteRemoteRefs",
            vec![session_json(session), Value::Object(m), run_json(o)],
            &o.call.cancel,
            None,
            || {
                done(
                    PushRefsOutcome {
                        remote: "origin".into(),
                        updates: Vec::new(),
                    },
                    None,
                )
            },
        ))
    }

    fn push_resolve<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PushRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PushParams>> {
        Box::pin(self.call(
            "push.resolve",
            vec![session_json(session), push_json(req)],
            &o.cancel,
            None,
            || PushParams {
                remote: "origin".into(),
                branch: "refs/heads/main".into(),
                remote_branch: "refs/heads/main".into(),
                force: PushForce::No,
                expect: LeaseExpect::TrackingRef,
                set_upstream: false,
                follow_tags: false,
                no_verify: false,
            },
        ))
    }

    fn clone_repository<'a>(
        &'a self,
        url: &'a str,
        dest: &'a str,
        opts: &'a CloneOptions,
        o: &'a CloneCallOptions,
    ) -> BoxFuture<'a, Result<CloneResult>> {
        Box::pin(self.call(
            "clone.clone",
            vec![json!(url), json!(dest), clone_json(opts)],
            &o.call.cancel,
            o.on_progress.clone(),
            || CloneResult {
                path: RepoPath::parse("/tmp/clone").expect("an absolute path"),
                kinds: vec![CloneKind::Full],
            },
        ))
    }

    fn credentials(&self) -> &CredentialRequestFlow {
        &self.credentials
    }

    fn proxy_current(&self) -> Option<ProxySettings> {
        lock(&self.proxy_current).as_ref().and_then(|f| f())
    }

    fn proxy_configure(&self, settings: Option<&ProxySettings>) -> Result<()> {
        let arg = settings.map_or(Value::Null, |s| {
            let mut m = Map::new();
            insert_opt(&mut m, "url", s.url.as_ref());
            insert_opt(&mut m, "noProxy", s.no_proxy.as_ref());
            insert_opt(
                &mut m,
                "caInfo",
                s.ca_info.as_ref().map(|p| p.to_string_lossy().into_owned()),
            );
            Value::Object(m)
        });
        self.record("proxy.configure", vec![arg], None);
        lock(&self.proxy_configure).as_ref().map_or(Ok(()), |f| f())
    }

    fn proxy_read<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitProxyConfig>> {
        Box::pin(self.call(
            "proxy.read",
            vec![session_json(session)],
            &o.cancel,
            None,
            || GitProxyConfig {
                proxy: None,
                ca_info: None,
            },
        ))
    }

    fn proxy_write<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        change: &'a GitProxyChange,
        scope: ConfigScope,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let mut m = Map::new();
        if let Some(v) = change_json(&change.proxy) {
            m.insert("proxy".into(), v);
        }
        if let Some(v) = change_json(&change.ca_info) {
            m.insert("caInfo".into(), v);
        }
        let scope = match scope {
            ConfigScope::Global => "global",
            ConfigScope::Local => "local",
            ConfigScope::Worktree => "worktree",
        };
        Box::pin(self.call(
            "proxy.write",
            vec![session_json(session), Value::Object(m), json!(scope)],
            &o.cancel,
            None,
            || (),
        ))
    }

    fn lfs_status<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LfsStatus>> {
        Box::pin(self.call(
            "lfs.status",
            vec![session_json(session)],
            &o.cancel,
            None,
            || LfsStatus {
                installed: true,
                tracked: false,
                patterns: Vec::new(),
            },
        ))
    }

    fn lfs_track<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        patterns: &'a [String],
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(self.call(
            "lfs.track",
            vec![session_json(session), json!(patterns)],
            &o.cancel,
            None,
            || vec!["*.psd".to_owned()],
        ))
    }

    fn lfs_untrack<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        patterns: &'a [String],
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(self.call(
            "lfs.untrack",
            vec![session_json(session), json!(patterns)],
            &o.cancel,
            None,
            || vec!["*.psd".to_owned()],
        ))
    }

    fn auto_fetch_configure(
        &self,
        session: &Arc<RepositorySession>,
        config: &AutoFetchConfig,
    ) -> Result<()> {
        let mut m = Map::new();
        m.insert("intervalMin".into(), json!(config.interval_min));
        insert_true(&mut m, "immediate", config.immediate);
        self.record(
            "autoFetch.configure",
            vec![session_json(session), Value::Object(m)],
            None,
        );
        lock(&self.auto_fetch_configure)
            .as_ref()
            .map_or(Ok(()), |f| f())
    }

    fn auto_fetch_pause(&self, reason: &str) {
        self.record("autoFetch.pause", vec![json!(reason)], None);
        lock(&self.pauses).insert(reason.to_owned());
    }

    fn auto_fetch_resume(&self, reason: Option<&str>) {
        self.record("autoFetch.resume", vec![json!(reason)], None);
        match reason {
            None => lock(&self.pauses).clear(),
            Some(r) => {
                lock(&self.pauses).remove(r);
            }
        }
    }

    fn auto_fetch_status(&self, session: &Arc<RepositorySession>) -> Option<AutoFetchStatus> {
        self.record("autoFetch.status", vec![session_json(session)], None);
        lock(&self.auto_fetch_status).as_ref().and_then(|f| f())
    }

    fn auto_fetch_pauses(&self) -> Vec<String> {
        self.pauses()
    }

    fn auto_fetch_events(&self) -> &EventBus<AutoFetchEvent> {
        &self.auto_fetch_events
    }

    fn commit_and_push<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        commit: &'a CommitRequest,
        push: &'a PushRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CompositeResult>> {
        let mut m = Map::new();
        m.insert("message".into(), json!(commit.message));
        insert_opt(&mut m, "amend", commit.amend);
        insert_opt(&mut m, "noVerify", commit.no_verify);
        insert_opt(&mut m, "sign", commit.sign);
        if !commit.co_authors.is_empty() {
            m.insert(
                "coAuthors".into(),
                json!(
                    commit
                        .co_authors
                        .iter()
                        .map(|a| json!({ "name": a.name, "email": a.email }))
                        .collect::<Vec<_>>()
                ),
            );
        }
        insert_opt(&mut m, "allowEmpty", commit.allow_empty);
        Box::pin(self.call(
            "commitAndPush",
            vec![session_json(session), Value::Object(m), push_json(push)],
            &o.call.cancel,
            None,
            || {
                let commit = done(json!({ "oid": "c".repeat(40) }), Some("jc"));
                CompositeResult {
                    status: CompositeStatus::Completed,
                    steps: vec![
                        CompositeStepOutcome::Ok {
                            name: "commit".into(),
                            value: serde_json::to_value(&commit).expect("json"),
                        },
                        CompositeStepOutcome::Ok {
                            name: "push".into(),
                            value: serde_json::to_value(done(push_outcome(), None)).expect("json"),
                        },
                    ],
                }
            },
        ))
    }
}
