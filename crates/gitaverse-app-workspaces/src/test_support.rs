//! Fakes and builders shared by the workspaces unit tests (port of
//! `workspaces/__fixtures__/fakes.ts`).

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};

use gitaverse_app_session::{
    BackgroundTasks, GenerationClock, OpenOptions, RefreshScheduler, RefreshSchedulerDeps,
    RefreshSchedulerOptions, RepoLock, RepoLockDeps, RepoSummary, RepositorySession, SessionCaches,
    SessionCachesOptions, SessionCore, SessionCoreInit, SessionVisibility,
};
use gitaverse_domain::{
    ConflictKind, HeadKind, HeadState, ObjectFormat, RefName, RepoId, RepoPath, RepoRelativePath,
    RepositoryInfo, RepositoryOperationState, StatusCode, StatusEntry, StatusModes, UntrackedMode,
    WorkingTreeStatus,
};
use gitaverse_kernel::{AppError, BoxFuture, ByteBudget, CallOptions, ErrorCode, Result};
use gitaverse_ports::{FileSystemPort, GitEngine, NoopDisposer, RemoveOptions};
use gitaverse_testing::read_model::{InMemoryReadModel, ScenarioBuilder, files};
use gitaverse_testing::{FakeClock, FakeMetrics, InMemoryDocumentStore, InMemoryFileSystem};

use crate::pool::lock;
use crate::sessions::{SessionProvider, WorkspaceSessions};
use crate::{Workspace, WorkspaceKind, WorkspaceRepo, WorkspaceService, WorkspaceServiceDeps};

/// Runs `f` to completion on the current thread.
pub(crate) fn run<F: Future>(f: F) -> F::Output {
    futures_lite::future::block_on(f)
}

/// Default call options.
pub(crate) fn o() -> CallOptions {
    CallOptions::default()
}

/// Options whose token is already cancelled.
pub(crate) fn cancelled() -> CallOptions {
    let opts = CallOptions::default();
    opts.cancel.cancel();
    opts
}

/// The error code of a result (panics on `Ok`).
pub(crate) fn code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    r.unwrap_err().code()
}

/// Yields `n` times so that futures polled together with this one make progress (TS
/// `await new Promise((r) => setTimeout(r, 3))`).
pub(crate) async fn settle(n: usize) {
    for _ in 0..n {
        futures_lite::future::yield_now().await;
    }
}

/// An error of `code`, with the `reason` detail when given.
pub(crate) fn err_of(code: ErrorCode, reason: Option<&str>) -> AppError {
    let e = AppError::new(code, gitaverse_kernel::Message::new("k", "f"));
    match reason {
        Some(r) => e.with_detail("reason", r),
        None => e,
    }
}

/// A real session nobody registered, over an in-memory engine (TS structural session fakes:
/// `id`, `path`, `visibility`, `info.isBare`). The id is `s:<path>`.
pub(crate) fn fake_session(
    path: &str,
    visibility: SessionVisibility,
    bare: bool,
) -> Arc<RepositorySession> {
    let git_dir = format!("{path}/.git");
    let info = RepositoryInfo {
        id: RepoId::parse(&format!("s:{path}")).unwrap(),
        worktree: (!bare).then(|| RepoPath::parse(path).unwrap()),
        git_dir: RepoPath::parse(&git_dir).unwrap(),
        common_dir: RepoPath::parse(&git_dir).unwrap(),
        is_bare: bare,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    };
    let clock = FakeClock::new();
    let model = InMemoryReadModel::new(
        &ScenarioBuilder::new()
            .commit("a", files(&[("a.txt", "a\n")]))
            .build(),
    );
    let engine = GitEngine::new(model.engine(), Arc::new(NoopDisposer));
    let generations = Arc::new(GenerationClock::new());
    let budget = ByteBudget::new(1_000_000);
    let caches = Arc::new(SessionCaches::new(
        Arc::clone(&generations),
        &budget.reserve("s", 1),
        SessionCachesOptions::default(),
    ));
    let lock = Arc::new(RepoLock::new(RepoLockDeps {
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(FakeMetrics::new()),
    }));
    let core = SessionCore::new(SessionCoreInit {
        id: info.id.clone(),
        info,
        engine,
        lock,
        caches,
        generations,
        visibility,
    });
    let refresh = RefreshScheduler::new(
        core.clone(),
        RefreshSchedulerDeps {
            clock: Arc::new(clock),
            fs: Arc::new(InMemoryFileSystem::new()),
            tasks: BackgroundTasks::new(),
        },
        &RefreshSchedulerOptions::default(),
    );
    Arc::new(RepositorySession::unregistered(core, refresh))
}

#[derive(Default)]
struct FakeState {
    /// Open sessions by path, in opening order.
    open: Vec<(String, Arc<RepositorySession>)>,
    opened: Vec<String>,
    closed: Vec<String>,
    visibilities: Vec<(String, Option<SessionVisibility>)>,
    fail_open: HashMap<String, AppError>,
    bare: HashSet<String>,
}

/// A fake registry: opens fake sessions, records opens and closes (TS `FakeSessions`).
#[derive(Default)]
pub(crate) struct FakeSessions {
    state: Mutex<FakeState>,
}

impl FakeSessions {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// A session that was open before workspace work (a tab).
    pub(crate) fn preopen(&self, path: &str, visibility: SessionVisibility) {
        let mut s = lock(&self.state);
        let bare = s.bare.contains(path);
        s.open
            .push((path.to_owned(), fake_session(path, visibility, bare)));
    }

    /// The user takes the session over (its visibility changes).
    pub(crate) fn take(&self, path: &str, visibility: SessionVisibility) {
        let session = lock(&self.state)
            .open
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, s)| Arc::clone(s));
        if let Some(s) = session {
            s.set_visibility(visibility);
        }
    }

    pub(crate) fn fail_open(&self, path: &str, error: AppError) {
        lock(&self.state).fail_open.insert(path.to_owned(), error);
    }

    pub(crate) fn set_bare(&self, path: &str) {
        lock(&self.state).bare.insert(path.to_owned());
    }

    pub(crate) fn opened(&self) -> Vec<String> {
        lock(&self.state).opened.clone()
    }

    pub(crate) fn closed(&self) -> Vec<String> {
        lock(&self.state).closed.clone()
    }

    /// The visibility each path was last opened with.
    pub(crate) fn visibilities(&self) -> Vec<Option<SessionVisibility>> {
        let s = lock(&self.state);
        let mut last: Vec<(String, Option<SessionVisibility>)> = Vec::new();
        for (p, v) in &s.visibilities {
            match last.iter_mut().find(|(q, _)| q == p) {
                Some(slot) => slot.1 = *v,
                None => last.push((p.clone(), *v)),
            }
        }
        last.into_iter().map(|(_, v)| v).collect()
    }

    pub(crate) fn open_count(&self) -> usize {
        lock(&self.state).open.len()
    }
}

impl SessionProvider for FakeSessions {
    fn open<'a>(
        &'a self,
        path: &'a Path,
        open: OpenOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<RepositorySession>>> {
        let path = path.to_string_lossy().into_owned();
        let r = {
            let mut s = lock(&self.state);
            if let Some(e) = s.fail_open.get(&path) {
                Err(e.clone())
            } else {
                s.opened.push(path.clone());
                s.visibilities.push((path.clone(), open.visibility));
                if let Some((_, session)) = s.open.iter().find(|(p, _)| *p == path) {
                    Ok(Arc::clone(session))
                } else {
                    let bare = s.bare.contains(&path);
                    let session = fake_session(
                        &path,
                        open.visibility.unwrap_or(SessionVisibility::Visible),
                        bare,
                    );
                    s.open.push((path, Arc::clone(&session)));
                    Ok(session)
                }
            }
        };
        Box::pin(std::future::ready(r))
    }

    fn close<'a>(&'a self, id: &'a RepoId, _opts: &'a CallOptions) -> BoxFuture<'a, ()> {
        let mut s = lock(&self.state);
        s.closed.push(id.as_str().to_owned());
        s.open.retain(|(_, session)| session.id != *id);
        Box::pin(std::future::ready(()))
    }

    fn list(&self) -> Vec<RepoSummary> {
        lock(&self.state)
            .open
            .iter()
            .map(|(path, s)| RepoSummary {
                id: s.id.clone(),
                path: path.clone(),
                git_dir: format!("{path}/.git"),
                common_dir: format!("{path}/.git"),
                worktree_group: format!("{path}/.git"),
                is_bare: s.info.is_bare,
                is_linked_worktree: false,
                visibility: s.visibility(),
                watching: false,
            })
            .collect()
    }
}

/// A [`WorkspaceSessions`] handle over `fake`.
pub(crate) fn sessions_of(fake: &Arc<FakeSessions>) -> WorkspaceSessions {
    WorkspaceSessions::new(Arc::clone(fake) as Arc<dyn SessionProvider>)
}

/// A status entry (TS `entry`).
pub(crate) fn entry(
    path: &str,
    index: StatusCode,
    worktree: StatusCode,
    conflict: Option<ConflictKind>,
) -> StatusEntry {
    StatusEntry {
        path: RepoRelativePath::parse(path).unwrap(),
        orig_path: None,
        index,
        worktree,
        submodule: None,
        modes: StatusModes {
            head: "100644".to_owned(),
            index: "100644".to_owned(),
            worktree: "100644".to_owned(),
        },
        conflict,
        path_lossy: false,
    }
}

/// A status on `main` with the given entries (TS `status`).
pub(crate) fn status(entries: Vec<StatusEntry>) -> WorkingTreeStatus {
    WorkingTreeStatus {
        head: HeadState {
            kind: HeadKind::Branch,
            ref_name: Some(RefName::parse("refs/heads/main").unwrap()),
            oid: None,
        },
        upstream: None,
        entries,
        stash_count: None,
        operation: RepositoryOperationState::None,
        untracked_mode: UntrackedMode::Normal,
        truncated: false,
    }
}

/// A manual workspace `w` over `repos` (id, path): names are the ids.
pub(crate) fn workspace_of(repos: &[(&str, &str)]) -> Workspace {
    Workspace {
        id: "w".to_owned(),
        name: "W".to_owned(),
        kind: WorkspaceKind::Manual,
        source: None,
        color: None,
        hidden: false,
        favourite: false,
        order: 0,
        repos: repos
            .iter()
            .map(|(id, path)| WorkspaceRepo {
                id: (*id).to_owned(),
                path: (*path).to_owned(),
                alias: None,
                name: (*id).to_owned(),
                favourite: false,
                missing: None,
            })
            .collect(),
        excluded: Vec::new(),
        created_at: 0,
        synced_at: None,
    }
}

/// Seeds `.git` markers so each path is a repository (TS `seedRepos`).
pub(crate) fn seed_repos(fs: &InMemoryFileSystem, paths: &[&str]) {
    for p in paths {
        fs.seed([(format!("{p}/.git/HEAD"), "ref: refs/heads/main\n")]);
    }
}

/// Removes `path` recursively.
pub(crate) fn remove_dir(fs: &InMemoryFileSystem, path: &str) {
    run(fs.remove(Path::new(path), &RemoveOptions { recursive: true }, &o())).unwrap();
}

/// A service over in-memory fakes (TS `harness`).
pub(crate) struct Harness {
    pub(crate) store: Arc<InMemoryDocumentStore>,
    pub(crate) clock: Arc<FakeClock>,
    pub(crate) fs: Arc<InMemoryFileSystem>,
    pub(crate) sessions: Arc<FakeSessions>,
    pub(crate) service: WorkspaceService,
}

impl Harness {
    /// Dependencies of another service over the same store, clock and file system.
    pub(crate) fn deps(&self) -> WorkspaceServiceDeps {
        WorkspaceServiceDeps::new(
            Arc::clone(&self.store) as _,
            Arc::clone(&self.clock) as _,
            Arc::clone(&self.fs) as _,
        )
    }
}

/// A service over in-memory fakes; `extra` adjusts its dependencies.
pub(crate) fn harness_with(extra: impl FnOnce(&mut WorkspaceServiceDeps)) -> Harness {
    let store = Arc::new(InMemoryDocumentStore::new());
    let clock = Arc::new(FakeClock::new());
    let fs = Arc::new(InMemoryFileSystem::new());
    let sessions = FakeSessions::new();
    let mut deps = WorkspaceServiceDeps::new(
        Arc::clone(&store) as _,
        Arc::clone(&clock) as _,
        Arc::clone(&fs) as Arc<dyn FileSystemPort>,
    );
    deps.sessions = Some(sessions_of(&sessions));
    extra(&mut deps);
    Harness {
        store,
        clock,
        fs,
        sessions,
        service: WorkspaceService::new(deps),
    }
}

/// A service over in-memory fakes.
pub(crate) fn harness() -> Harness {
    harness_with(|_| {})
}

/// The in-memory file system with faults a test switches on: `read_dir` of `failing` fails with
/// `Io` (the in-memory file system can only fail the next call of an operation, whatever its
/// path), and every listing comes back in an order picked by `shuffle` (a seed).
pub(crate) struct TestFs {
    pub(crate) inner: InMemoryFileSystem,
    pub(crate) failing: Option<String>,
    pub(crate) shuffle: Option<u64>,
}

impl TestFs {
    /// `inner` whose `read_dir` of `path` fails.
    pub(crate) fn failing(inner: InMemoryFileSystem, path: &str) -> Self {
        Self {
            inner,
            failing: Some(path.to_owned()),
            shuffle: None,
        }
    }

    /// `inner` whose listings come back in an order picked by `seed`.
    pub(crate) fn shuffled(inner: InMemoryFileSystem, seed: u64) -> Self {
        Self {
            inner,
            failing: None,
            shuffle: Some(seed),
        }
    }
}

/// A deterministic permutation of `entries` (Fisher-Yates over a xorshift sequence).
fn permute<T>(entries: &mut [T], seed: u64) {
    let mut x = seed | 1;
    for i in (1..entries.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let j = usize::try_from(x % (i as u64 + 1)).unwrap();
        entries.swap(i, j);
    }
}

impl FileSystemPort for TestFs {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        self.inner.read_file(path, opts)
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        self.inner.read_text(path, opts)
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.write_file_atomic(path, data, opts)
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<gitaverse_ports::FileStat>>> {
        self.inner.stat(path, opts)
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<gitaverse_ports::DirEntry>>> {
        if self
            .failing
            .as_deref()
            .is_some_and(|f| path == Path::new(f))
        {
            let e = AppError::new(ErrorCode::Io, gitaverse_kernel::Message::new("k", "denied"));
            return Box::pin(std::future::ready(Err(e)));
        }
        let seed = self.shuffle;
        let listing = self.inner.read_dir(path, opts);
        Box::pin(async move {
            let mut entries = listing.await?;
            if let Some(seed) = seed {
                permute(&mut entries, seed);
            }
            Ok(entries)
        })
    }

    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.inner.mkdirp(path, opts)
    }

    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.remove(path, remove, opts)
    }

    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<std::path::PathBuf>> {
        self.inner.realpath(path, opts)
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.rename(from, to, opts)
    }

    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        self.inner.exists(path, opts)
    }
}
