//! Unit-test world of the remote services (port of `remote/__fixtures__/world.ts`): a
//! [`FakeGit`] repository (refs, objects, index, worktree) with configuration, upstreams and
//! ancestry, plus a fake `RemotePort` whose remotes are maps of refs over the same object store.
//! The real pipeline (registry, executor, snapshots, journal) runs on top, so handlers, undo and
//! redo are exercised end to end without git.
//!
//! Differences from TypeScript:
//!
//! - TS replaces engine methods in tests (`Object.assign(h.world.engine.config, { get })`);
//!   the world offers scripted failures instead: [`RemoteWorld::fail_nth`] (the n-th next call
//!   of a method fails) and [`RemoteWorld::fail_refs_list_if`] (a predicate over the call
//!   number and the patterns).
//! - Recorded calls keep the options without the askpass session itself (only its
//!   environment), so recording a call never keeps a session alive.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_lock::{OnceCell, RwLock};
use futures_lite::future::or;
use gitaverse_app_commands::{
    CommandExecutor, CommandExecutorDeps, CommandRegistry, CommandResult, JournalEntry, OpEvent,
    RunOptions, SnapshotStore, SnapshotStoreOptions, UndoBackupStrategy, UndoJournal,
};
use gitaverse_app_remote::{RemoteServices, RemoteServicesDeps, create_remote_services};
use gitaverse_app_session::{
    EngineFactory, OpenOptions, RefreshSchedulerOptions, RepositoryRegistry,
    RepositoryRegistryDeps, RepositorySession, ResourceGovernor, ResourceGovernorOptions,
};
use gitaverse_application_testing::commands::{FAKE_ROOT, FakeGit, FakeGitOptions, GitObject};
use gitaverse_domain::{
    Commit, CommitSummary, ConfigEntry, ConfigScope as EntryScope, HeadState, Oid, Ref, RefName,
    RepoPath, RepoRelativePath, RepositoryInfo, Revspec, StashRef, TreeEntry, TreeEntryType,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, DetailValue, ErrorCode, LinkedToken,
    Message, Metrics, Priority, Release, Result, ResultStream, Secret, StreamSummary,
};
use gitaverse_ports::{
    AskpassHandler, AskpassRequest, AskpassSession, AskpassStarterPort, AutostashOutcome,
    BranchCreateOptions, BranchDeleteOptions, BranchPort, BranchRenameOptions, CheckoutOptions,
    CloneOptions, CloneResult, CommitLogPort, CommitQuery, ConfigPort, ConfigScope,
    ContainingRefKind, FetchOptions, FetchRemotes, FetchResult, FileSystemPort, FileWatcherPort,
    ForceWithLease, GitEngine, LeaseExpect, LfsStatus, LsRemoteOptions, LsRemoteResult,
    MergeOptions, MergeOutcome, MergePort, MergePreview, NetworkOperation, NetworkOptions,
    ProgressEvent, ProgressMessage, ProgressPhase, ProgressSource, ProgressUpdate, ProxySettings,
    PushOptions, PushRefStatus, PushRefUpdate, PushRejection, PushResult, RebaseMerges, RebasePort,
    RebaseStartOptions, RefChange, RefChangeKind, RefEnrichField, RefListOptions, RefsPort, Remote,
    RemoteAddOptions, RemotePort, RemoteRef, RemoteSetUrlOptions, SequenceOutcome, StallTimeout,
    StoppedOutcome, UpstreamOptions,
};
use gitaverse_testing::{
    FakeClock, FakeFileWatcher, FakeMetrics, InMemoryDocumentStore, RecordingLogger,
};
use tracing::subscriber::DefaultGuard;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn ready<'a, T: Send + 'a>(r: Result<T>) -> BoxFuture<'a, Result<T>> {
    Box::pin(std::future::ready(r))
}

/// The fake's error for `code` (TS `appError`).
pub fn app_error(code: ErrorCode) -> AppError {
    AppError::new(code, Message::new("fake.error", code.as_str()))
}

/// One fake remote: its URLs and its refs (heads and tags), sharing the local object store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeRemote {
    pub url: String,
    pub push_urls: Vec<String>,
    pub fetch: Vec<String>,
    pub no_tags: bool,
    pub refs: BTreeMap<String, Oid>,
}

/// An upstream of a local branch (`remote` may be `.`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    pub remote: String,
    pub merge: String,
}

/// The network options a call received (the askpass session as its environment).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedNetwork {
    pub askpass_env: Option<BTreeMap<String, String>>,
    pub proxy: Option<ProxySettings>,
    pub stall_timeout: StallTimeout,
    pub priority: Option<Priority>,
}

impl RecordedNetwork {
    fn of(network: &NetworkOptions, opts: &CallOptions) -> Self {
        Self {
            askpass_env: network.askpass.as_ref().map(|s| s.env().clone()),
            proxy: network.proxy.clone(),
            stall_timeout: network.stall_timeout,
            priority: opts.priority,
        }
    }
}

/// The arguments of a recorded call of the fake remote port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallArgs {
    Add(RemoteAddOptions),
    Remove(String),
    Rename(String, String),
    SetUrl(String, String, bool),
    LsRemote(String, LsRemoteOptions),
    Fetch(FetchOptions),
    Push(PushOptions),
    Clone(String, PathBuf, CloneOptions),
}

/// A recorded call of the fake remote port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCall {
    pub method: &'static str,
    pub args: CallArgs,
    pub options: Option<RecordedNetwork>,
}

type RefsListHook = Box<dyn Fn(usize, &[String]) -> bool + Send + Sync>;

/// A scripted failure: `(method, calls to let through first, code, details)`.
type Failure = (String, usize, ErrorCode, Vec<(String, DetailValue)>);

struct WorldState {
    remotes: Vec<(String, FakeRemote)>,
    config: Vec<ConfigEntry>,
    upstreams: HashMap<String, Upstream>,
    calls: Vec<RemoteCall>,
    failures: Vec<Failure>,
    hold: Option<Arc<RwLock<()>>>,
    progress: Vec<ProgressEvent>,
    refs_list_hook: Option<RefsListHook>,
    refs_list_calls: usize,
}

struct WorldInner {
    local: FakeGit,
    state: Mutex<WorldState>,
}

/// The world. `local` is the repository; the remotes the remote side. Helpers build commits on
/// either side; [`fail_next`](Self::fail_next) scripts a failure of the fake ports.
///
/// Cloning shares the world.
#[derive(Clone)]
pub struct RemoteWorld {
    inner: Arc<WorldInner>,
}

impl fmt::Debug for RemoteWorld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteWorld").finish_non_exhaustive()
    }
}

/// Options of [`RemoteWorld::with_options`].
#[derive(Debug, Clone, Default)]
pub struct RemoteWorldOptions {
    /// Remote names (default `origin`).
    pub remotes: Option<Vec<String>>,
    /// A bare repository.
    pub bare: bool,
}

fn default_progress() -> Vec<ProgressEvent> {
    vec![
        ProgressEvent::Progress(ProgressUpdate {
            source: ProgressSource::Local,
            phase: ProgressPhase::Receiving,
            title: "Receiving objects".to_owned(),
            current: 1,
            total: Some(2),
            percent: Some(50),
            bytes: None,
            bytes_per_second: None,
            done: false,
        }),
        ProgressEvent::Message(ProgressMessage {
            source: ProgressSource::Remote,
            text: "remote: hello".to_owned(),
        }),
    ]
}

impl Default for RemoteWorld {
    fn default() -> Self {
        Self::new()
    }
}

impl RemoteWorld {
    /// A world with one remote, `origin`.
    pub fn new() -> Self {
        Self::with_options(&RemoteWorldOptions::default())
    }

    /// A world with `o`.
    pub fn with_options(o: &RemoteWorldOptions) -> Self {
        let local = FakeGit::with_options(&FakeGitOptions {
            worktree_name: None,
            bare: o.bare,
        });
        let world = Self {
            inner: Arc::new(WorldInner {
                local,
                state: Mutex::new(WorldState {
                    remotes: Vec::new(),
                    config: Vec::new(),
                    upstreams: HashMap::new(),
                    calls: Vec::new(),
                    failures: Vec::new(),
                    hold: None,
                    progress: default_progress(),
                    refs_list_hook: None,
                    refs_list_calls: 0,
                }),
            }),
        };
        let names = o
            .remotes
            .clone()
            .unwrap_or_else(|| vec!["origin".to_owned()]);
        for name in names {
            world.add_remote(&name, None);
        }
        world
    }

    fn st(&self) -> MutexGuard<'_, WorldState> {
        lock(&self.inner.state)
    }

    /// The local repository.
    pub fn local(&self) -> &FakeGit {
        &self.inner.local
    }

    /// The repository.
    pub fn info(&self) -> RepositoryInfo {
        self.inner.local.info().clone()
    }

    // --- remotes -----------------------------------------------------------------------------

    /// Adds a remote (default URL `https://example.test/<name>.git`).
    pub fn add_remote(&self, name: &str, url: Option<&str>) {
        let url = url.map_or_else(|| format!("https://example.test/{name}.git"), str::to_owned);
        let r = FakeRemote {
            url: url.clone(),
            push_urls: Vec::new(),
            fetch: vec![format!("+refs/heads/*:refs/remotes/{name}/*")],
            no_tags: false,
            refs: BTreeMap::new(),
        };
        {
            let mut st = self.st();
            st.remotes.retain(|(n, _)| n != name);
            st.remotes.push((name.to_owned(), r));
        }
        self.set_config(&format!("remote.{name}.url"), &url);
    }

    /// Whether the remote `name` exists.
    pub fn has_remote(&self, name: &str) -> bool {
        self.st().remotes.iter().any(|(n, _)| n == name)
    }

    /// The remote `name`.
    pub fn remote(&self, name: &str) -> Option<FakeRemote> {
        self.st()
            .remotes
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, r)| r.clone())
    }

    /// Changes the remote `name` behind the services' back.
    pub fn update_remote(&self, name: &str, f: impl FnOnce(&mut FakeRemote)) {
        let mut st = self.st();
        if let Some((_, r)) = st.remotes.iter_mut().find(|(n, _)| n == name) {
            f(r);
        }
    }

    /// Deletes the remote `name` behind the services' back (TS `remotes.delete`).
    pub fn delete_remote(&self, name: &str) {
        self.st().remotes.retain(|(n, _)| n != name);
    }

    /// Renames a remote entry behind the services' back (TS `remotes.delete` + `remotes.set`).
    pub fn move_remote(&self, from: &str, to: &str) {
        let mut st = self.st();
        if let Some(i) = st.remotes.iter().position(|(n, _)| n == from) {
            let (_, r) = st.remotes.remove(i);
            st.remotes.retain(|(n, _)| n != to);
            st.remotes.push((to.to_owned(), r));
        }
    }

    /// Deletes every remote (TS `remotes.clear()`).
    pub fn clear_remotes(&self) {
        self.st().remotes.clear();
    }

    /// The ref `name` on the remote `remote`.
    pub fn remote_ref(&self, remote: &str, name: &str) -> Option<Oid> {
        self.remote(remote).and_then(|r| r.refs.get(name).cloned())
    }

    /// Sets the ref `name` on the remote `remote`.
    pub fn set_remote_ref(&self, remote: &str, name: &str, oid: &Oid) {
        self.update_remote(remote, |r| {
            r.refs.insert(name.to_owned(), oid.clone());
        });
    }

    /// The remote's record as the port lists it (TS `remoteRecord`).
    pub fn remote_record(&self, name: &str) -> Remote {
        let r = self.remote(name);
        Remote {
            name: name.to_owned(),
            fetch_url: r.as_ref().map(|r| r.url.clone()),
            push_urls: r.as_ref().map(|r| r.push_urls.clone()).unwrap_or_default(),
            fetch_refspecs: r.as_ref().map(|r| r.fetch.clone()).unwrap_or_default(),
            credentials_in_url: r.as_ref().is_some_and(|r| {
                r.url.split_once("://").is_some_and(|(_, rest)| {
                    rest.split('/').next().is_some_and(|h| h.contains('@'))
                })
            }),
        }
    }

    // --- failures ----------------------------------------------------------------------------

    /// Makes the next call of `method` (`list`, `fetch`, `config.get`, ...) fail with `code`.
    pub fn fail_next(&self, method: &str, code: ErrorCode) {
        self.fail_nth_with(method, 1, code, Vec::new());
    }

    /// Makes the `nth` next call of `method` (1: the next one) fail with `code`.
    pub fn fail_nth(&self, method: &str, nth: usize, code: ErrorCode) {
        self.fail_nth_with(method, nth, code, Vec::new());
    }

    /// [`fail_nth`](Self::fail_nth) with error details.
    pub fn fail_nth_with(
        &self,
        method: &str,
        nth: usize,
        code: ErrorCode,
        details: Vec<(String, DetailValue)>,
    ) {
        self.st()
            .failures
            .push((method.to_owned(), nth.saturating_sub(1), code, details));
    }

    /// Fails every `refs.list` call for which `f(call number from 1, patterns)` is true.
    pub fn fail_refs_list_if(&self, f: impl Fn(usize, &[String]) -> bool + Send + Sync + 'static) {
        let mut st = self.st();
        st.refs_list_hook = Some(Box::new(f));
        st.refs_list_calls = 0;
    }

    /// Removes the `refs.list` predicate.
    pub fn clear_refs_list_hook(&self) {
        self.st().refs_list_hook = None;
    }

    fn fail(&self, method: &str) -> Option<AppError> {
        let mut st = self.st();
        let i = st.failures.iter().position(|(m, _, _, _)| m == method)?;
        if st.failures[i].1 > 0 {
            st.failures[i].1 -= 1;
            return None;
        }
        let (_, _, code, details) = st.failures.remove(i);
        Some(
            details
                .into_iter()
                .fold(app_error(code), |e, (k, v)| e.with_detail(k, v)),
        )
    }

    // --- network control ---------------------------------------------------------------------

    /// Makes network operations wait until the returned guard is dropped (TS `hold`).
    pub fn hold(&self) -> async_lock::RwLockWriteGuardArc<()> {
        let gate = Arc::new(RwLock::new(()));
        let guard = gate.try_write_arc().expect("a fresh lock");
        self.st().hold = Some(gate);
        guard
    }

    /// Stops holding later operations (TS `hold = undefined`).
    pub fn release_hold(&self) {
        self.st().hold = None;
    }

    /// The progress events every fetch and clone emits.
    pub fn progress(&self) -> Vec<ProgressEvent> {
        self.st().progress.clone()
    }

    /// The calls of the fake remote port so far.
    pub fn calls(&self) -> Vec<RemoteCall> {
        self.st().calls.clone()
    }

    /// The calls of `method` so far.
    pub fn calls_of(&self, method: &str) -> Vec<RemoteCall> {
        self.calls()
            .into_iter()
            .filter(|c| c.method == method)
            .collect()
    }

    /// The options of the last push.
    pub fn last_push(&self) -> Option<PushOptions> {
        self.calls_of("push").pop().and_then(|c| match c.args {
            CallArgs::Push(p) => Some(p),
            _ => None,
        })
    }

    fn record(&self, method: &'static str, args: CallArgs, options: Option<RecordedNetwork>) {
        self.st().calls.push(RemoteCall {
            method,
            args,
            options,
        });
    }

    // --- configuration -----------------------------------------------------------------------

    /// The last value of `key` (case-insensitive).
    pub fn get_config(&self, key: &str) -> Option<String> {
        let k = key.to_lowercase();
        self.st()
            .config
            .iter()
            .rev()
            .find(|e| e.key.to_lowercase() == k)
            .map(|e| e.value.clone())
    }

    /// Replaces `key` with one local value.
    pub fn set_config(&self, key: &str, value: &str) {
        self.unset_config(key);
        self.st().config.push(ConfigEntry {
            key: key.to_owned(),
            value: value.to_owned(),
            scope: EntryScope::Local,
            origin: "file:.git/config".to_owned(),
        });
    }

    /// Removes every value of `key`.
    pub fn unset_config(&self, key: &str) {
        let k = key.to_lowercase();
        self.st().config.retain(|e| e.key.to_lowercase() != k);
    }

    /// Puts `entries` before the configuration (TS `config.unshift`).
    pub fn prepend_config(&self, entries: Vec<ConfigEntry>) {
        let mut st = self.st();
        let rest = std::mem::take(&mut st.config);
        st.config = entries;
        st.config.extend(rest);
    }

    /// Every configuration entry.
    pub fn config(&self) -> Vec<ConfigEntry> {
        self.st().config.clone()
    }

    // --- upstreams ---------------------------------------------------------------------------

    /// The upstream of `branch`.
    pub fn upstream(&self, branch: &str) -> Option<Upstream> {
        self.st().upstreams.get(branch).cloned()
    }

    /// Sets the upstream of `branch`.
    pub fn set_upstream(&self, branch: &str, remote: &str, merge: &str) {
        self.st().upstreams.insert(
            branch.to_owned(),
            Upstream {
                remote: remote.to_owned(),
                merge: merge.to_owned(),
            },
        );
    }

    /// Number of branches with an upstream.
    pub fn upstream_count(&self) -> usize {
        self.st().upstreams.len()
    }

    /// Clears every upstream.
    pub fn clear_upstreams(&self) {
        self.st().upstreams.clear();
    }

    // --- history helpers ---------------------------------------------------------------------

    /// A commit with `parents` and `files`, not on any ref.
    pub fn commit(&self, parents: &[Oid], files: &[(&str, &str)], msg: &str) -> Oid {
        let local = &self.inner.local;
        let entries: Vec<TreeEntry> = files
            .iter()
            .map(|(path, content)| TreeEntry {
                path: RepoRelativePath::parse(path).unwrap(),
                mode: "100644".to_owned(),
                entry_type: TreeEntryType::Blob,
                oid: local.put_blob(content),
                size: None,
            })
            .collect();
        let tree = local.put_tree(&entries);
        local.put_commit(&tree, parents, msg)
    }

    /// A commit on top of `parent`, not on any ref.
    pub fn child(&self, parent: &Oid) -> Oid {
        self.commit(std::slice::from_ref(parent), &[], "c")
    }

    /// Whether `a` is an ancestor of (or equal to) `b` in the object store.
    pub fn is_ancestor(&self, a: &Oid, b: &Oid) -> bool {
        let mut seen: HashSet<Oid> = HashSet::new();
        let mut stack = vec![b.clone()];
        while let Some(x) = stack.pop() {
            if !seen.insert(x.clone()) {
                continue;
            }
            if x == *a {
                return true;
            }
            if let Some(GitObject::Commit { parents, .. }) = self.inner.local.object(x.as_str()) {
                stack.extend(parents);
            }
        }
        false
    }

    /// Sets up `main` checked out at a commit with an upstream `origin/main` at the same
    /// commit.
    pub fn tracked(&self) -> Oid {
        self.tracked_on("main", "origin")
    }

    /// [`tracked`](Self::tracked) for `branch` on `remote`.
    pub fn tracked_on(&self, branch: &str, remote: &str) -> Oid {
        let c = self.inner.local.commit_files(&[("a.txt", "a\n")], "base");
        self.set_remote_ref(remote, &format!("refs/heads/{branch}"), &c);
        self.inner
            .local
            .set_ref(&format!("refs/remotes/{remote}/{branch}"), &c);
        self.set_upstream(
            &format!("refs/heads/{branch}"),
            remote,
            &format!("refs/heads/{branch}"),
        );
        c
    }

    /// Copies remote refs into tracking refs and tags (with prune); returns the changes.
    fn fetch_now(&self, names: &[String], prune: bool) -> Vec<RefChange> {
        let local = &self.inner.local;
        let before = local.refs();
        for name in names {
            let Some(r) = self.remote(name) else {
                continue;
            };
            let prefix = format!("refs/remotes/{name}/");
            let mut seen: HashSet<String> = HashSet::new();
            for (r_name, oid) in &r.refs {
                if let Some(short) = r_name.strip_prefix("refs/heads/") {
                    let tracking = format!("{prefix}{short}");
                    local.set_ref(&tracking, oid);
                    seen.insert(tracking);
                } else if r_name.starts_with("refs/tags/") && !r.no_tags && !local.has_ref(r_name) {
                    local.set_ref(r_name, oid);
                }
            }
            if prune {
                for existing in local.refs().keys() {
                    if existing.starts_with(&prefix) && !seen.contains(existing) {
                        local.delete_ref(existing);
                    }
                }
            }
        }
        let after = local.refs();
        let mut names: Vec<&String> = before.keys().chain(after.keys()).collect();
        names.sort();
        names.dedup();
        names
            .into_iter()
            .filter_map(|r| {
                let from = before.get(r).cloned();
                let to = after.get(r).cloned();
                if from == to {
                    return None;
                }
                let kind = match (&from, &to) {
                    (None, _) => RefChangeKind::Created,
                    (_, None) => RefChangeKind::Deleted,
                    _ => RefChangeKind::Updated,
                };
                Some(RefChange {
                    ref_name: r.clone(),
                    kind,
                    from,
                    to,
                })
            })
            .collect()
    }

    fn push_now(&self, opts: &PushOptions) -> Result<PushResult> {
        let local = &self.inner.local;
        let Some(mut r) = self.remote(&opts.remote) else {
            return Err(app_error(ErrorCode::NotFound));
        };
        let mut updates = Vec::new();
        if opts.tags {
            for (name, oid) in local.refs() {
                if !name.starts_with("refs/tags/") {
                    continue;
                }
                let had = r.refs.contains_key(&name);
                r.refs.insert(name.clone(), oid);
                updates.push(PushRefUpdate {
                    src: Some(name.clone()),
                    dst: name,
                    status: if had {
                        PushRefStatus::UpToDate
                    } else {
                        PushRefStatus::Created
                    },
                    summary: String::new(),
                    rejection: None,
                    reason: None,
                });
            }
        }
        let rejected =
            |src: &str, dst: &str, rejection: PushRejection, reason: &str| PushRefUpdate {
                src: Some(src.to_owned()),
                dst: dst.to_owned(),
                status: PushRefStatus::Rejected,
                summary: "[rejected]".to_owned(),
                rejection: Some(rejection),
                reason: Some(reason.to_owned()),
            };
        let detail = |u: &PushRefUpdate| {
            let json = serde_json::to_value(u).unwrap();
            DetailValue::Map(
                json.as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            v.as_str().map_or(DetailValue::Null, DetailValue::from),
                        )
                    })
                    .collect(),
            )
        };
        for spec in &opts.refspecs {
            if opts.delete {
                if r.refs.remove(spec).is_none() {
                    self.update_remote(&opts.remote, |x| *x = r.clone());
                    return Err(app_error(ErrorCode::NotFound).with_detail("ref", spec.as_str()));
                }
                if let Some(short) = spec.strip_prefix("refs/heads/") {
                    local.delete_ref(&format!("refs/remotes/{}/{short}", opts.remote));
                }
                updates.push(PushRefUpdate {
                    src: None,
                    dst: spec.clone(),
                    status: PushRefStatus::Deleted,
                    summary: "[deleted]".to_owned(),
                    rejection: None,
                    reason: None,
                });
                continue;
            }
            let (src, dst) = spec.split_once(':').unwrap_or((spec.as_str(), ""));
            let Some(oid) = local.ref_oid(src) else {
                return Err(app_error(ErrorCode::UnknownRevision).with_detail("ref", src));
            };
            let current = r.refs.get(dst).cloned();
            let lease = match &opts.force_with_lease {
                ForceWithLease::Leases(leases) => leases.iter().find(|l| l.ref_name == dst),
                _ => None,
            };
            let stale = match lease.map(|l| &l.expect) {
                Some(LeaseExpect::Absent) => current.is_some(),
                Some(LeaseExpect::Oid(o)) => current.as_ref() != Some(o),
                Some(LeaseExpect::TrackingRef) | None => false,
            };
            if stale {
                let u = rejected(src, dst, PushRejection::StaleInfo, "stale info");
                return Err(app_error(ErrorCode::StaleInfo)
                    .with_detail("updates", DetailValue::List(vec![detail(&u)])));
            }
            let ff = current.as_ref().is_none_or(|c| self.is_ancestor(c, &oid));
            if !ff && opts.force_with_lease == ForceWithLease::Off {
                let u = rejected(src, dst, PushRejection::FetchFirst, "fetch first");
                return Err(app_error(ErrorCode::NonFastForward)
                    .with_detail("updates", DetailValue::List(vec![detail(&u)])));
            }
            r.refs.insert(dst.to_owned(), oid.clone());
            if let Some(short) = dst.strip_prefix("refs/heads/") {
                local.set_ref(&format!("refs/remotes/{}/{short}", opts.remote), &oid);
            }
            if opts.set_upstream && src.starts_with("refs/heads/") {
                self.set_upstream(src, &opts.remote, dst);
            }
            updates.push(PushRefUpdate {
                src: Some(src.to_owned()),
                dst: dst.to_owned(),
                status: match (&current, ff) {
                    (None, _) => PushRefStatus::Created,
                    (Some(_), true) => PushRefStatus::FastForward,
                    (Some(_), false) => PushRefStatus::Forced,
                },
                summary: String::new(),
                rejection: None,
                reason: None,
            });
        }
        self.update_remote(&opts.remote, |x| *x = r);
        Ok(PushResult { updates })
    }

    /// Waits for the hold (if any) or the cancellation.
    async fn held(&self, cancel: &CancellationToken) -> Result<()> {
        let hold = self.st().hold.clone();
        let Some(hold) = hold else {
            return Ok(());
        };
        let cancel = cancel.clone();
        or(
            async move {
                drop(hold.read().await);
                Ok(())
            },
            async move { Err(cancel.cancelled().await) },
        )
        .await
    }

    // --- engine ------------------------------------------------------------------------------

    /// The engine over the world: the fake's ports, with the world's configuration, upstreams,
    /// ancestry and branch upstream writes.
    pub fn engine(&self) -> GitEngine {
        let base = self.inner.local.engine();
        let ports = Arc::new(WorldPorts {
            world: self.clone(),
            refs: Arc::clone(&base.refs),
            log: Arc::clone(&base.log),
            branch: base.branch.clone().unwrap(),
        });
        GitEngine {
            refs: Arc::clone(&ports) as Arc<dyn RefsPort>,
            log: Arc::clone(&ports) as Arc<dyn CommitLogPort>,
            config: Arc::clone(&ports) as Arc<dyn ConfigPort>,
            branch: Some(ports as Arc<dyn BranchPort>),
            ..base
        }
    }

    /// The fake remote port over the world.
    pub fn port(&self) -> Arc<dyn RemotePort> {
        Arc::new(WorldRemote {
            world: self.clone(),
        })
    }

    fn resolve(&self, rev: &str) -> Option<Oid> {
        if self.inner.local.object(rev).is_some() {
            return Oid::parse(rev).ok();
        }
        self.inner.local.ref_oid(rev)
    }
}

// --- the engine's overrides ----------------------------------------------------------------------

struct WorldPorts {
    world: RemoteWorld,
    refs: Arc<dyn RefsPort>,
    log: Arc<dyn CommitLogPort>,
    branch: Arc<dyn BranchPort>,
}

impl RefsPort for WorldPorts {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        list: &'a RefListOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        Box::pin(async move {
            let hooked = {
                let mut st = self.world.st();
                st.refs_list_calls += 1;
                let n = st.refs_list_calls;
                st.refs_list_hook
                    .as_ref()
                    .is_some_and(|f| f(n, &list.patterns))
            };
            if hooked {
                return Err(app_error(ErrorCode::Io));
            }
            let listed = self.refs.list(repo, list, opts).await?;
            let upstreams = self.world.st().upstreams.clone();
            Ok(listed
                .into_iter()
                .map(|mut r| {
                    if let Some(up) = upstreams.get(r.name.as_str()) {
                        let upstream = if up.remote == "." {
                            up.merge.clone()
                        } else {
                            format!(
                                "refs/remotes/{}/{}",
                                up.remote,
                                up.merge.strip_prefix("refs/heads/").unwrap_or(&up.merge)
                            )
                        };
                        r.upstream = RefName::parse(&upstream).ok();
                        r.upstream_remote = Some(up.remote.clone());
                    }
                    r
                })
                .collect())
        })
    }

    fn enrich<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        refs: &'a [RefName],
        fields: &'a [RefEnrichField],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        self.refs.enrich(repo, refs, fields, opts)
    }

    fn stashes<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<StashRef>>> {
        self.refs.stashes(repo, opts)
    }
}

impl CommitLogPort for WorldPorts {
    fn commit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Commit>> {
        self.log.commit(repo, oid, opts)
    }

    fn commits<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Commit>>> {
        self.log.commits(repo, oids, opts)
    }

    fn search(
        &self,
        repo: &RepositoryInfo,
        query: &CommitQuery,
        opts: &CallOptions,
    ) -> ResultStream<CommitSummary> {
        self.log.search(repo, query, opts)
    }

    fn rev_parse<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.log.rev_parse(repo, rev, opts)
    }

    fn merge_base<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        self.log.merge_base(repo, a, b, opts)
    }

    fn is_ancestor<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<bool>> {
        if let Some(e) = self.world.fail("log.isAncestor") {
            return ready(Err(e));
        }
        let (Some(ra), Some(rb)) = (
            self.world.resolve(a.as_str()),
            self.world.resolve(b.as_str()),
        ) else {
            return ready(Err(app_error(ErrorCode::UnknownRevision)));
        };
        ready(Ok(self.world.is_ancestor(&ra, &rb)))
    }

    fn containing_refs<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        kind: ContainingRefKind,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RefName>>> {
        self.log.containing_refs(repo, oid, kind, opts)
    }
}

impl ConfigPort for WorldPorts {
    fn list<'a>(
        &'a self,
        _repo: Option<&'a RepositoryInfo>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>> {
        let r = match self.world.fail("config.list") {
            Some(e) => Err(e),
            None => Ok(self.world.config()),
        };
        ready(r)
    }

    fn get<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        key: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        let r = match self.world.fail("config.get") {
            Some(e) => Err(e),
            None => Ok(self.world.get_config(key)),
        };
        ready(r)
    }

    fn set<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        key: &'a str,
        value: &'a str,
        _scope: ConfigScope,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.world.fail("config.set") {
            return ready(Err(e));
        }
        self.world.set_config(key, value);
        ready(Ok(()))
    }

    fn unset<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        key: &'a str,
        _scope: ConfigScope,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.world.unset_config(key);
        ready(Ok(()))
    }
}

impl BranchPort for WorldPorts {
    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        create: &'a BranchCreateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        self.branch.create(repo, create, opts)
    }

    fn delete<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        delete: &'a BranchDeleteOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.branch.delete(repo, delete, opts)
    }

    fn rename<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rename: &'a BranchRenameOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        self.branch.rename(repo, rename, opts)
    }

    fn checkout<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        checkout: &'a CheckoutOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        self.branch.checkout(repo, checkout, opts)
    }

    fn set_upstream<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        upstream: &'a UpstreamOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.world.fail("branch.setUpstream") {
            return ready(Err(e));
        }
        let branch = upstream.branch.as_str();
        match &upstream.upstream {
            None => {
                self.world.st().upstreams.remove(branch);
            }
            Some(up) => {
                let Some(rest) = up.as_str().strip_prefix("refs/remotes/") else {
                    return ready(Err(app_error(ErrorCode::InvalidArgument)));
                };
                let Some((remote, short)) = rest.split_once('/') else {
                    return ready(Err(app_error(ErrorCode::InvalidArgument)));
                };
                self.world
                    .set_upstream(branch, remote, &format!("refs/heads/{short}"));
            }
        }
        ready(Ok(()))
    }
}

// --- the remote port ---------------------------------------------------------------------------

struct WorldRemote {
    world: RemoteWorld,
}

fn not_found(name: &str) -> AppError {
    app_error(ErrorCode::NotFound).with_detail("name", name)
}

impl RemotePort for WorldRemote {
    fn list<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Remote>>> {
        if let Some(e) = self.world.fail("list") {
            return ready(Err(e));
        }
        let names: Vec<String> = self
            .world
            .st()
            .remotes
            .iter()
            .map(|(n, _)| n.clone())
            .collect();
        ready(Ok(names
            .iter()
            .map(|n| self.world.remote_record(n))
            .collect()))
    }

    fn add<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        add: &'a RemoteAddOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Remote>> {
        self.world.record("add", CallArgs::Add(add.clone()), None);
        if let Some(e) = self.world.fail("add") {
            return ready(Err(e));
        }
        if self.world.has_remote(&add.name) {
            return ready(Err(app_error(ErrorCode::PreconditionFailed)));
        }
        self.world.add_remote(&add.name, Some(&add.url));
        self.world
            .update_remote(&add.name, |r| r.no_tags = add.no_tags);
        if add.no_tags {
            self.world
                .set_config(&format!("remote.{}.tagopt", add.name), "--no-tags");
        }
        ready(Ok(self.world.remote_record(&add.name)))
    }

    fn remove<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        name: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.world
            .record("remove", CallArgs::Remove(name.to_owned()), None);
        if let Some(e) = self.world.fail("remove") {
            return ready(Err(e));
        }
        if !self.world.has_remote(name) {
            return ready(Err(not_found(name)));
        }
        self.world.delete_remote(name);
        let local = self.world.local();
        let prefix = format!("refs/remotes/{name}/");
        for r in local.refs().keys() {
            if r.starts_with(&prefix) {
                local.delete_ref(r);
            }
        }
        let config_prefix = format!("remote.{name}.");
        {
            let mut st = self.world.st();
            st.upstreams.retain(|_, up| up.remote != name);
            st.config.retain(|e| !e.key.starts_with(&config_prefix));
        }
        ready(Ok(()))
    }

    fn rename<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        from: &'a str,
        to: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Remote>> {
        self.world.record(
            "rename",
            CallArgs::Rename(from.to_owned(), to.to_owned()),
            None,
        );
        if !self.world.has_remote(from) {
            return ready(Err(not_found(from)));
        }
        self.world.move_remote(from, to);
        let local = self.world.local();
        let prefix = format!("refs/remotes/{from}/");
        for (r, oid) in local.refs() {
            if let Some(rest) = r.strip_prefix(&prefix) {
                local.delete_ref(&r);
                local.set_ref(&format!("refs/remotes/{to}/{rest}"), &oid);
            }
        }
        let config_prefix = format!("remote.{from}.");
        {
            let mut st = self.world.st();
            for up in st.upstreams.values_mut() {
                if up.remote == from {
                    to.clone_into(&mut up.remote);
                }
            }
            for e in &mut st.config {
                if let Some(rest) = e.key.strip_prefix(&config_prefix) {
                    e.key = format!("remote.{to}.{rest}");
                }
            }
        }
        ready(Ok(self.world.remote_record(to)))
    }

    fn set_url<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        name: &'a str,
        url: &'a str,
        set_url: &'a RemoteSetUrlOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Remote>> {
        self.world.record(
            "setUrl",
            CallArgs::SetUrl(name.to_owned(), url.to_owned(), set_url.push),
            None,
        );
        if let Some(e) = self.world.fail("setUrl") {
            return ready(Err(e));
        }
        if !self.world.has_remote(name) {
            return ready(Err(not_found(name)));
        }
        if set_url.push {
            self.world.update_remote(name, |r| {
                if r.push_urls.is_empty() {
                    r.push_urls.push(url.to_owned());
                } else {
                    url.clone_into(&mut r.push_urls[0]);
                }
            });
            self.world
                .set_config(&format!("remote.{name}.pushurl"), url);
        } else {
            self.world
                .update_remote(name, |r| url.clone_into(&mut r.url));
            self.world.set_config(&format!("remote.{name}.url"), url);
        }
        ready(Ok(self.world.remote_record(name)))
    }

    fn ls_remote<'a>(
        &'a self,
        _repo: Option<&'a RepositoryInfo>,
        remote_or_url: &'a str,
        ls: &'a LsRemoteOptions,
        network: &'a NetworkOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LsRemoteResult>> {
        self.world.record(
            "lsRemote",
            CallArgs::LsRemote(remote_or_url.to_owned(), ls.clone()),
            Some(RecordedNetwork::of(network, opts)),
        );
        if let Some(e) = self.world.fail("lsRemote") {
            return ready(Err(e));
        }
        let refs = self
            .world
            .remote(remote_or_url)
            .map(|r| r.refs)
            .unwrap_or_default();
        ready(Ok(LsRemoteResult {
            refs: refs
                .into_iter()
                .map(|(name, oid)| RemoteRef {
                    name,
                    oid,
                    peeled: None,
                    symref: None,
                })
                .collect(),
            head: None,
        }))
    }

    fn fetch(
        &self,
        _repo: &RepositoryInfo,
        fetch: &FetchOptions,
        network: &NetworkOptions,
        opts: &CallOptions,
    ) -> NetworkOperation<FetchResult> {
        self.world.record(
            "fetch",
            CallArgs::Fetch(fetch.clone()),
            Some(RecordedNetwork::of(network, opts)),
        );
        let world = self.world.clone();
        let fetch = fetch.clone();
        fake_operation(
            move |cancel, emit| async move {
                world.held(&cancel).await?;
                cancel.check()?;
                if let Some(e) = world.fail("fetch") {
                    return Err(e);
                }
                for e in world.progress() {
                    emit.emit(e);
                }
                let names: Vec<String> = match &fetch.remotes {
                    FetchRemotes::All => {
                        world.st().remotes.iter().map(|(n, _)| n.clone()).collect()
                    }
                    FetchRemotes::Names(n) => n.clone(),
                };
                if let Some(missing) = names.iter().find(|n| !world.has_remote(n)) {
                    return Err(not_found(missing));
                }
                let prune =
                    fetch.prune || world.get_config("fetch.prune").as_deref() == Some("true");
                Ok(FetchResult {
                    updates: world.fetch_now(&names, prune),
                })
            },
            &opts.cancel,
        )
    }

    fn push(
        &self,
        _repo: &RepositoryInfo,
        push: &PushOptions,
        network: &NetworkOptions,
        opts: &CallOptions,
    ) -> NetworkOperation<PushResult> {
        self.world.record(
            "push",
            CallArgs::Push(push.clone()),
            Some(RecordedNetwork::of(network, opts)),
        );
        let world = self.world.clone();
        let push = push.clone();
        fake_operation(
            move |cancel, _emit| async move {
                world.held(&cancel).await?;
                cancel.check()?;
                if let Some(e) = world.fail("push") {
                    return Err(e);
                }
                world.push_now(&push)
            },
            &opts.cancel,
        )
    }

    fn clone_repository(
        &self,
        url: &str,
        dest: &Path,
        clone: &CloneOptions,
        network: &NetworkOptions,
        opts: &CallOptions,
    ) -> NetworkOperation<CloneResult> {
        self.world.record(
            "clone",
            CallArgs::Clone(url.to_owned(), dest.to_path_buf(), clone.clone()),
            Some(RecordedNetwork::of(network, opts)),
        );
        let world = self.world.clone();
        let depth = clone.depth;
        let dest = dest.to_string_lossy().into_owned();
        fake_operation(
            move |cancel, emit| async move {
                world.held(&cancel).await?;
                cancel.check()?;
                if let Some(e) = world.fail("clone") {
                    return Err(e);
                }
                for e in world.progress() {
                    emit.emit(e);
                }
                Ok(CloneResult {
                    path: RepoPath::parse(&dest)?,
                    kinds: vec![if depth.is_none() {
                        gitaverse_ports::CloneKind::Full
                    } else {
                        gitaverse_ports::CloneKind::Shallow
                    }],
                })
            },
            &opts.cancel,
        )
    }

    fn lfs_status<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LfsStatus>> {
        ready(Ok(LfsStatus {
            installed: true,
            tracked: false,
            patterns: Vec::new(),
        }))
    }
}

// --- fake network operations ---------------------------------------------------------------------

/// Collects the progress events of a fake operation.
#[derive(Clone, Default)]
pub struct Emitter(Arc<Mutex<Vec<ProgressEvent>>>);

impl Emitter {
    /// Records `e` (delivered once the operation completes).
    pub fn emit(&self, e: ProgressEvent) {
        lock(&self.0).push(e);
    }
}

struct SharedWork<R> {
    cell: OnceCell<Result<R>>,
    work: async_lock::Mutex<Option<BoxFuture<'static, Result<R>>>>,
    _link: LinkedToken,
}

impl<R: Clone> SharedWork<R> {
    async fn get(&self) -> Result<R> {
        self.cell
            .get_or_init(|| async {
                let work = self.work.lock().await.take();
                match work {
                    Some(w) => w.await,
                    None => Err(AppError::internal("the fake operation ran twice")),
                }
            })
            .await
            .clone()
    }
}

/// A finished network operation over `work` (events are delivered once it completes; TS
/// `fakeOperation`). Whichever of the stream and the result is polled first drives `work`.
pub fn fake_operation<R, F, Fut>(work: F, external: &CancellationToken) -> NetworkOperation<R>
where
    R: Clone + Send + Sync + 'static,
    F: FnOnce(CancellationToken, Emitter) -> Fut,
    Fut: Future<Output = Result<R>> + Send + 'static,
{
    let link = external.child();
    let emitter = Emitter::default();
    let fut = work(link.token().clone(), emitter.clone());
    let shared = Arc::new(SharedWork {
        cell: OnceCell::new(),
        work: async_lock::Mutex::new(Some(Box::pin(fut))),
        _link: link,
    });
    let for_result = Arc::clone(&shared);
    let result: BoxFuture<'static, Result<R>> = Box::pin(async move { for_result.get().await });
    let progress = ResultStream::new(move |push, _token| async move {
        let r = shared.get().await;
        let events = lock(&emitter.0).clone();
        let count = u64::try_from(events.len()).unwrap_or(u64::MAX);
        for e in events {
            push.push(e).await;
        }
        r.map(|_| StreamSummary {
            count,
            partial: false,
        })
    });
    NetworkOperation { progress, result }
}

// --- askpass -------------------------------------------------------------------------------------

#[derive(Default)]
struct AskpassState {
    handlers: Vec<AskpassHandler>,
    released: usize,
    fail_start: Option<ErrorCode>,
}

/// A recording askpass starter (TS `FakeAskpass`).
#[derive(Clone, Default)]
pub struct FakeAskpass {
    state: Arc<Mutex<AskpassState>>,
}

struct FakeAskpassSession {
    env: BTreeMap<String, String>,
    state: Arc<Mutex<AskpassState>>,
}

impl AskpassSession for FakeAskpassSession {
    fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    fn pending(&self) -> usize {
        0
    }
}

impl Drop for FakeAskpassSession {
    fn drop(&mut self) {
        lock(&self.state).released += 1;
    }
}

impl FakeAskpass {
    /// A starter that records its handlers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes every later start fail with `code`.
    pub fn fail_start(&self, code: ErrorCode) {
        lock(&self.state).fail_start = Some(code);
    }

    /// Number of sessions released.
    pub fn released(&self) -> usize {
        lock(&self.state).released
    }

    /// Number of sessions started.
    pub fn started(&self) -> usize {
        lock(&self.state).handlers.len()
    }

    /// Asks the most recent handler, as git would.
    pub fn ask(&self, request: AskpassRequest) -> BoxFuture<'static, Result<Option<Secret>>> {
        let handler = lock(&self.state)
            .handlers
            .last()
            .cloned()
            .expect("no askpass session");
        handler(request, CancellationToken::new())
    }
}

impl AskpassStarterPort for FakeAskpass {
    fn start<'a>(
        &'a self,
        handler: AskpassHandler,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<dyn AskpassSession>>> {
        let mut st = lock(&self.state);
        if let Some(code) = st.fail_start {
            return ready(Err(app_error(code)));
        }
        st.handlers.push(handler);
        drop(st);
        ready(Ok(Arc::new(FakeAskpassSession {
            env: [("GIT_ASKPASS".to_owned(), "/fake/askpass".to_owned())]
                .into_iter()
                .collect(),
            state: Arc::clone(&self.state),
        })))
    }
}

// --- merge and rebase ----------------------------------------------------------------------------

/// What the scripted integration ports answer next.
#[derive(Debug, Clone)]
pub enum Scripted {
    /// `{ status: 'stopped', conflicts, head }`.
    Stopped { conflicts: usize, head: Option<Oid> },
    /// `{ status: 'upToDate', head }`.
    UpToDate,
    /// `{ status: 'fastForward', head }`.
    FastForward,
    /// `{ status: 'completed', head, autostash }` (rebase).
    Completed {
        head: Option<Oid>,
        autostash: Option<AutostashOutcome>,
    },
    /// An error.
    Error(AppError),
}

/// One call of the integration ports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntegrationCall {
    Merge {
        source: String,
        ff: gitaverse_ports::FastForwardMode,
    },
    Rebase {
        upstream: String,
        autostash: Option<bool>,
        rebase_merges: RebaseMerges,
    },
}

struct PortsState {
    calls: Vec<IntegrationCall>,
    next: Option<Scripted>,
}

/// Scripted merge and rebase ports for pulls (TS `integrationPorts`).
#[derive(Clone)]
pub struct IntegrationPorts {
    world: RemoteWorld,
    state: Arc<Mutex<PortsState>>,
}

fn stopped(conflicts: usize, head: Option<Oid>) -> StoppedOutcome {
    StoppedOutcome {
        reason: gitaverse_ports::StopReason::Conflicts,
        operation: gitaverse_domain::RepositoryOperationState::None,
        conflicts: (0..conflicts)
            .map(|i| gitaverse_ports::ConflictEntry {
                path: RepoRelativePath::parse(&format!("c{i}.txt")).unwrap(),
                path_lossy: false,
                kind: gitaverse_domain::ConflictKind::BothModified,
                entry_type: gitaverse_ports::ConflictEntryType::File,
                base: None,
                ours: None,
                theirs: None,
            })
            .collect(),
        head,
    }
}

impl IntegrationPorts {
    /// Ports over `world`.
    pub fn new(world: &RemoteWorld) -> Self {
        Self {
            world: world.clone(),
            state: Arc::new(Mutex::new(PortsState {
                calls: Vec::new(),
                next: None,
            })),
        }
    }

    /// The calls so far.
    pub fn calls(&self) -> Vec<IntegrationCall> {
        lock(&self.state).calls.clone()
    }

    /// Scripts the next answer.
    pub fn script(&self, next: Scripted) {
        lock(&self.state).next = Some(next);
    }

    /// The merge port.
    pub fn merge(&self) -> Arc<dyn MergePort> {
        Arc::new(self.clone())
    }

    /// The rebase port.
    pub fn rebase(&self) -> Arc<dyn RebasePort> {
        Arc::new(self.clone())
    }

    /// Default: a merge commit on top of HEAD and the upstream (moves HEAD's branch).
    fn integrate(&self, kind: &str, source: &str) -> Oid {
        let local = self.world.local();
        let head = local.head_oid();
        let up = local
            .ref_oid(source)
            .or_else(|| Oid::parse(source).ok())
            .unwrap();
        let parents: Vec<Oid> = head.into_iter().chain(std::iter::once(up)).collect();
        let merged = self.world.commit(&parents, &[], kind);
        if let gitaverse_application_testing::commands::FakeHead::Branch(r) = local.head() {
            local.set_ref(&r, &merged);
        }
        merged
    }

    fn take(&self, call: IntegrationCall) -> Option<Scripted> {
        let mut st = lock(&self.state);
        st.calls.push(call);
        st.next.take()
    }
}

impl MergePort for IntegrationPorts {
    fn merge<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        merge: &'a MergeOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MergeOutcome>> {
        let scripted = self.take(IntegrationCall::Merge {
            source: merge.source.as_str().to_owned(),
            ff: merge.ff,
        });
        let r = match scripted {
            Some(Scripted::Error(e)) => Err(e),
            Some(Scripted::Stopped { conflicts, head }) => {
                Ok(MergeOutcome::Stopped(stopped(conflicts, head)))
            }
            Some(Scripted::UpToDate) => Ok(MergeOutcome::UpToDate { head: None }),
            Some(Scripted::FastForward) => Ok(MergeOutcome::FastForward { head: None }),
            Some(Scripted::Completed { head, .. }) => Ok(MergeOutcome::Merged { head }),
            None => Ok(MergeOutcome::Merged {
                head: Some(self.integrate("merge", merge.source.as_str())),
            }),
        };
        ready(r)
    }

    fn preview<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _base: Option<&'a Revspec>,
        _ours: &'a Revspec,
        _theirs: &'a Revspec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MergePreview>> {
        ready(Err(app_error(ErrorCode::Unsupported)))
    }
}

impl RebasePort for IntegrationPorts {
    fn start<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        rebase: &'a RebaseStartOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>> {
        let upstream = rebase
            .upstream
            .as_ref()
            .map(|u| u.as_str().to_owned())
            .unwrap_or_default();
        let scripted = self.take(IntegrationCall::Rebase {
            upstream: upstream.clone(),
            autostash: rebase.autostash,
            rebase_merges: rebase.rebase_merges,
        });
        let r = match scripted {
            Some(Scripted::Error(e)) => Err(e),
            Some(Scripted::Stopped { conflicts, head }) => {
                Ok(SequenceOutcome::Stopped(stopped(conflicts, head)))
            }
            Some(Scripted::UpToDate | Scripted::FastForward) => {
                Ok(SequenceOutcome::UpToDate { head: None })
            }
            Some(Scripted::Completed { head, autostash }) => {
                Ok(SequenceOutcome::Completed { head, autostash })
            }
            None => Ok(SequenceOutcome::Completed {
                head: Some(self.integrate("rebase", &upstream)),
                autostash: None,
            }),
        };
        ready(r)
    }
}

// --- the harness ---------------------------------------------------------------------------------

struct WorldFactory {
    info: RepositoryInfo,
    engine: GitEngine,
}

impl EngineFactory for WorldFactory {
    fn discover<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        ready(Ok(self.info.clone()))
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        ready(Ok(self.engine.clone()))
    }
}

/// The pipeline over a world (TS `WorldHarness`).
pub struct WorldHarness {
    pub world: RemoteWorld,
    pub sessions: Arc<RepositoryRegistry>,
    pub session: Arc<RepositorySession>,
    pub registry: Arc<CommandRegistry>,
    pub executor: Arc<CommandExecutor>,
    pub journal: Arc<UndoJournal>,
    pub clock: FakeClock,
    pub logs: RecordingLogger,
    pub events: Arc<Mutex<Vec<OpEvent>>>,
    pub fs: Arc<dyn FileSystemPort>,
    _subscriptions: Vec<Release>,
    _log_guard: DefaultGuard,
}

impl WorldHarness {
    /// Undoes the newest entry.
    pub async fn undo(&self) -> Result<CommandResult<JournalEntry>> {
        self.journal
            .undo(&self.session, &*self.executor, &CallOptions::default())
            .await
    }

    /// Redoes the oldest undone entry.
    pub async fn redo(&self) -> Result<CommandResult<JournalEntry>> {
        self.journal
            .redo(&self.session, &*self.executor, &CallOptions::default())
            .await
    }

    /// The journal entries.
    pub async fn entries(&self) -> Vec<JournalEntry> {
        self.journal
            .load(&self.session, &CallOptions::default())
            .await
            .unwrap()
    }

    /// Runs `command_type` with raw `params` through the pipeline.
    pub async fn run(
        &self,
        command_type: &str,
        params: serde_json::Value,
    ) -> Result<CommandResult> {
        self.executor
            .run(
                &self.session,
                &gitaverse_app_commands::CommandSpec::new(command_type, params),
                &RunOptions::default(),
            )
            .await
    }

    /// The executor events so far.
    pub fn events(&self) -> Vec<OpEvent> {
        lock(&self.events).clone()
    }

    /// A command context over the session (TS `ctx()`).
    pub fn context(&self) -> gitaverse_app_commands::CommandContext {
        gitaverse_app_commands::CommandContext::new(
            Arc::clone(&self.session),
            gitaverse_app_commands::command_engine(&self.session.engine),
            CancellationToken::new(),
            |_| {},
            |_| {},
        )
    }

    /// The error-level log messages so far.
    pub fn errors_logged(&self) -> Vec<String> {
        self.logs.messages(Some(gitaverse_kernel::LogLevel::Error))
    }

    /// Closes the session.
    pub async fn dispose(&self) {
        self.sessions.dispose().await;
    }
}

/// Builds the pipeline (real registry, executor, snapshots, journal) over `world`.
pub async fn world_harness(world: RemoteWorld) -> WorldHarness {
    let logs = RecordingLogger::new();
    let log_guard = logs.install();
    let clock = FakeClock::new();
    let fs: Arc<dyn FileSystemPort> = Arc::clone(world.local().fs()) as Arc<dyn FileSystemPort>;
    let info = world.info();
    let governor = Arc::new(ResourceGovernor::new(
        ResourceGovernorOptions {
            total_bytes: 64 * 1024 * 1024,
            max_cat_file_processes: 4,
            background_after: Duration::from_mins(10),
        },
        Arc::new(clock.clone()),
    ));
    let sessions = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: Arc::new(WorldFactory {
            info: info.clone(),
            engine: world.engine(),
        }),
        watcher: Arc::new(FakeFileWatcher::new()) as Arc<dyn FileWatcherPort>,
        fs: Arc::clone(&fs),
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(FakeMetrics::new()) as Arc<dyn Metrics>,
        governor,
        refresh: RefreshSchedulerOptions {
            idle_refresh_index: Some(Duration::ZERO),
            prefetch_status: Some(false),
            ..RefreshSchedulerOptions::default()
        },
    }));
    let path = info
        .worktree
        .as_ref()
        .unwrap_or(&info.git_dir)
        .as_str()
        .to_owned();
    let session = sessions
        .open(
            Path::new(&path),
            OpenOptions::default(),
            &CallOptions::default(),
        )
        .await
        .expect("open the world session");
    let registry = Arc::new(CommandRegistry::new());
    let snapshots = Arc::new(SnapshotStore::new(
        Arc::new(clock.clone()),
        SnapshotStoreOptions {
            backup: Some(Arc::new(UndoBackupStrategy::new(Arc::clone(&fs)))),
            max_backup_bytes: None,
            max_walk: None,
        },
    ));
    let journal = Arc::new(UndoJournal::new(
        Arc::new(InMemoryDocumentStore::new()),
        Arc::new(clock.clone()),
        Arc::clone(&fs),
    ));
    let executor = Arc::new(CommandExecutor::new(CommandExecutorDeps {
        registry: Arc::clone(&registry),
        journal: Arc::clone(&journal),
        snapshots,
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(FakeMetrics::new()) as Arc<dyn Metrics>,
        fs: Arc::clone(&fs),
    }));
    let events: Arc<Mutex<Vec<OpEvent>>> = Arc::default();
    let recorded = Arc::clone(&events);
    let subscription = executor.events.on(move |e| lock(&recorded).push(e.clone()));
    WorldHarness {
        world,
        sessions,
        session,
        registry,
        executor,
        journal,
        clock,
        logs,
        events,
        fs,
        _subscriptions: vec![subscription],
        _log_guard: log_guard,
    }
}

/// Options of [`services_of`].
#[derive(Clone, Default)]
pub struct ServicesOptions {
    pub askpass: Option<Arc<dyn AskpassStarterPort>>,
    pub merge: Option<Arc<dyn MergePort>>,
    pub rebase: Option<Arc<dyn RebasePort>>,
    pub credential_timeout: Option<Duration>,
}

/// Remote services over a world harness, with the handlers registered.
pub fn services_of(h: &WorldHarness, o: ServicesOptions) -> RemoteServices {
    let mut deps = RemoteServicesDeps::new(
        Arc::clone(&h.executor),
        h.world.port(),
        Arc::new(h.clock.clone()),
        Arc::clone(&h.fs),
    );
    deps.askpass = o.askpass;
    deps.merge = o.merge;
    deps.rebase = o.rebase;
    deps.credential_timeout = o.credential_timeout;
    let s = create_remote_services(&deps);
    for handler in &s.handlers {
        h.registry
            .register(Arc::clone(handler))
            .expect("register a handler")
            .detach();
    }
    s
}

/// The fake root of the world's worktree.
pub const ROOT: &str = FAKE_ROOT;
