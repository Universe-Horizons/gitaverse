//! The in-memory repository of the unit tests (TS `FakeRepo`).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use gitaverse_app_commands::{CommandContext, RepoSnapshot, command_engine};
use gitaverse_app_session::{
    BackgroundTasks, GenerationClock, RefreshScheduler, RefreshSchedulerDeps,
    RefreshSchedulerOptions, RepoLock, RepoLockDeps, RepositorySession, SessionCaches,
    SessionCachesOptions, SessionCore, SessionCoreInit, SessionVisibility,
};
use gitaverse_domain::{
    ConfigEntry, ConfigScope, ConflictKind, HeadKind, HeadState, ObjectFormat, Oid, RefName,
    RepoId, RepoPath, RepoRelativePath, RepositoryInfo, RepositoryOperationState, StatusCode,
    StatusEntry, StatusModes,
};
use gitaverse_kernel::{AppError, ByteBudget, CancellationToken};
use gitaverse_ports::{ConflictEntry, ConflictEntryType, GitEngine, NoopDisposer};
use gitaverse_testing::read_model::{InMemoryReadModel, ScenarioBuilder, files};
use gitaverse_testing::{FakeClock, FakeMetrics, InMemoryFileSystem, RecordingLogger};

use super::ports::FakePorts;

/// A deterministic 40-hex object id for a label (TS `oidOf`).
pub(crate) fn oid_of(label: &str) -> String {
    let mut out = String::with_capacity(40);
    for lane in 0u64..5 {
        let mix = u32::try_from((lane * 0x9e37_79b9) & 0xffff_ffff).unwrap();
        let mut h: u32 = 0x811c_9dc5 ^ mix;
        for c in label.encode_utf16() {
            h = (h ^ u32::from(c)).wrapping_mul(0x0100_0193);
        }
        let _ = write!(out, "{h:08x}");
    }
    out
}

/// One commit of the model.
#[derive(Debug, Clone)]
pub(crate) struct FakeCommit {
    pub(crate) oid: String,
    pub(crate) parents: Vec<String>,
    pub(crate) subject: String,
    pub(crate) tree: String,
}

/// HEAD of the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FakeHead {
    pub(crate) kind: HeadKind,
    pub(crate) ref_name: Option<String>,
    pub(crate) oid: Option<String>,
}

/// The model's mutable state.
#[derive(Debug)]
pub(crate) struct Model {
    pub(crate) commits: HashMap<String, FakeCommit>,
    pub(crate) refs: BTreeMap<String, String>,
    pub(crate) upstreams: HashMap<String, String>,
    pub(crate) worktree_paths: HashMap<String, String>,
    pub(crate) remote_contains: HashMap<String, Vec<String>>,
    pub(crate) head: FakeHead,
    pub(crate) orig_head: Option<String>,
    pub(crate) op: RepositoryOperationState,
    /// The index tree; `None` while unmerged.
    pub(crate) index: Option<String>,
    pub(crate) status: Vec<StatusEntry>,
    /// Answers of the next status reads, before the model's (TS replaced `status.status`).
    pub(crate) status_script: VecDeque<Vec<StatusEntry>>,
    pub(crate) config: Vec<ConfigEntry>,
    pub(crate) calls: Vec<String>,
    failures: HashMap<String, VecDeque<AppError>>,
    nth: HashMap<String, Vec<(usize, AppError)>>,
    counts: HashMap<String, usize>,
}

impl Model {
    /// Adds a commit with parent ids and returns its id.
    pub(crate) fn add_commit(&mut self, label: &str, parents: Vec<String>) -> String {
        let oid = oid_of(label);
        self.commits.insert(
            oid.clone(),
            FakeCommit {
                oid: oid.clone(),
                parents,
                subject: label.to_owned(),
                tree: oid_of(&format!("tree:{label}")),
            },
        );
        oid
    }

    fn tree_of(&self, oid: &str) -> String {
        self.commits
            .get(oid)
            .map_or_else(|| oid_of(&format!("tree:{oid}")), |c| c.tree.clone())
    }

    /// Moves HEAD's branch (or detached HEAD) to `oid`.
    pub(crate) fn move_head(&mut self, oid: &str) {
        if self.head.kind == HeadKind::Branch
            && let Some(r) = &self.head.ref_name
        {
            self.refs.insert(r.clone(), oid.to_owned());
        }
        self.head.oid = Some(oid.to_owned());
        self.index = Some(self.tree_of(oid));
    }

    /// The failure planned for this call of `method`, if any (counts the call).
    pub(crate) fn fail(&mut self, method: &str) -> Option<AppError> {
        let count = {
            let c = self.counts.entry(method.to_owned()).or_insert(0);
            *c += 1;
            *c
        };
        if let Some(queue) = self.failures.get_mut(method)
            && let Some(e) = queue.pop_front()
        {
            return Some(e);
        }
        let planned = self.nth.get_mut(method)?;
        let at = planned.iter().position(|(n, _)| *n == count)?;
        Some(planned.remove(at).1)
    }

    /// Records a mutating call and returns its planned failure.
    pub(crate) fn record(&mut self, method: &str, detail: &str) -> Option<AppError> {
        self.calls.push(if detail.is_empty() {
            method.to_owned()
        } else {
            format!("{method} {detail}")
        });
        self.fail(method)
    }

    /// Resolves a revision of the model (`HEAD`, `ORIG_HEAD`, a full id, a ref or short name).
    pub(crate) fn resolve(&self, rev: &str) -> Option<String> {
        match rev {
            "HEAD" => return self.head.oid.clone(),
            "ORIG_HEAD" => return self.orig_head.clone(),
            _ => {}
        }
        if is_hex40(rev) {
            return self.commits.contains_key(rev).then(|| rev.to_owned());
        }
        for c in [
            rev.to_owned(),
            format!("refs/heads/{rev}"),
            format!("refs/tags/{rev}"),
            format!("refs/remotes/{rev}"),
        ] {
            if let Some(v) = self.refs.get(&c) {
                return Some(v.clone());
            }
        }
        None
    }

    /// Every commit reachable from `oid` (including it).
    pub(crate) fn ancestors(&self, oid: &str) -> HashSet<String> {
        let mut seen = HashSet::new();
        let mut stack = vec![oid.to_owned()];
        while let Some(o) = stack.pop() {
            if !seen.insert(o.clone()) {
                continue;
            }
            if let Some(c) = self.commits.get(&o) {
                stack.extend(c.parents.iter().cloned());
            }
        }
        seen
    }

    pub(crate) fn head_state(&self) -> HeadState {
        let h = &self.head;
        HeadState {
            kind: h.kind,
            ref_name: match h.kind {
                HeadKind::Detached => None,
                _ => h.ref_name.as_deref().map(|r| RefName::parse(r).unwrap()),
            },
            oid: h.oid.as_deref().map(|o| Oid::parse(o).unwrap()),
        }
    }
}

fn is_hex40(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) struct Shared {
    pub(crate) info: RepositoryInfo,
    pub(crate) model: Mutex<Model>,
}

impl Shared {
    pub(crate) fn model(&self) -> MutexGuard<'_, Model> {
        self.model.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The in-memory repository (TS `FakeRepo`).
pub(crate) struct FakeRepo {
    pub(crate) shared: Arc<Shared>,
    /// Logs of the code under test, once installed (TS `logger`).
    pub(crate) logger: RecordingLogger,
    session: OnceLock<Arc<RepositorySession>>,
}

impl Default for FakeRepo {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeRepo {
    /// A repository with a worktree at `/repo`.
    pub(crate) fn new() -> Self {
        Self::with(false)
    }

    /// A bare repository.
    pub(crate) fn bare() -> Self {
        Self::with(true)
    }

    fn with(bare: bool) -> Self {
        let info = RepositoryInfo {
            id: RepoId::parse("fake-repo").unwrap(),
            worktree: (!bare).then(|| RepoPath::parse("/repo").unwrap()),
            git_dir: RepoPath::parse("/repo/.git").unwrap(),
            common_dir: RepoPath::parse("/repo/.git").unwrap(),
            is_bare: bare,
            is_shallow: false,
            object_format: ObjectFormat::Sha1,
        };
        let model = Model {
            commits: HashMap::new(),
            refs: BTreeMap::new(),
            upstreams: HashMap::new(),
            worktree_paths: HashMap::new(),
            remote_contains: HashMap::new(),
            head: FakeHead {
                kind: HeadKind::Unborn,
                ref_name: Some("refs/heads/main".to_owned()),
                oid: None,
            },
            orig_head: None,
            op: RepositoryOperationState::None,
            index: None,
            status: Vec::new(),
            status_script: VecDeque::new(),
            config: Vec::new(),
            calls: Vec::new(),
            failures: HashMap::new(),
            nth: HashMap::new(),
            counts: HashMap::new(),
        };
        Self {
            shared: Arc::new(Shared {
                info,
                model: Mutex::new(model),
            }),
            logger: RecordingLogger::new(),
            session: OnceLock::new(),
        }
    }

    /// The repository.
    pub(crate) fn info(&self) -> &RepositoryInfo {
        &self.shared.info
    }

    /// The model, locked.
    pub(crate) fn m(&self) -> MutexGuard<'_, Model> {
        self.shared.model()
    }

    /// Adds a commit (parents by label) and returns its id; the first commit starts `main`.
    pub(crate) fn commit(&self, label: &str, parents: &[&str]) -> String {
        self.commit_with(label, parents, label)
    }

    /// [`commit`](Self::commit) with a subject.
    pub(crate) fn commit_with(&self, label: &str, parents: &[&str], subject: &str) -> String {
        let oid = oid_of(label);
        let parents: Vec<String> = parents.iter().map(|p| self.oid(p)).collect();
        let mut m = self.m();
        m.commits.insert(
            oid.clone(),
            FakeCommit {
                oid: oid.clone(),
                parents,
                subject: subject.to_owned(),
                tree: oid_of(&format!("tree:{label}")),
            },
        );
        if m.head.kind == HeadKind::Unborn {
            m.head = FakeHead {
                kind: HeadKind::Branch,
                ref_name: Some("refs/heads/main".to_owned()),
                oid: Some(oid.clone()),
            };
            m.refs.insert("refs/heads/main".to_owned(), oid.clone());
            m.index = Some(m.tree_of(&oid));
        }
        oid
    }

    /// The id of a label (or an id as is).
    #[expect(clippy::unused_self, reason = "a method of the repository, as in TS")]
    pub(crate) fn oid(&self, label_or_oid: &str) -> String {
        if is_hex40(label_or_oid) {
            label_or_oid.to_owned()
        } else {
            oid_of(label_or_oid)
        }
    }

    /// The tree of a commit.
    pub(crate) fn tree_of(&self, oid: &str) -> String {
        self.m().tree_of(oid)
    }

    /// Sets HEAD on a branch (created at `at` when given).
    pub(crate) fn on_branch(&self, name: &str, at: Option<&str>) {
        let r = format!("refs/heads/{name}");
        let at = at.map(|a| self.oid(a));
        let mut m = self.m();
        if let Some(at) = at {
            m.refs.insert(r.clone(), at);
        }
        let oid = m.refs.get(&r).cloned();
        if let Some(o) = &oid {
            m.index = Some(m.tree_of(o));
        }
        m.head = FakeHead {
            kind: HeadKind::Branch,
            ref_name: Some(r),
            oid,
        };
    }

    /// Detaches HEAD at a commit.
    pub(crate) fn detach(&self, at: &str) {
        let oid = self.oid(at);
        let mut m = self.m();
        m.index = Some(m.tree_of(&oid));
        m.head = FakeHead {
            kind: HeadKind::Detached,
            ref_name: None,
            oid: Some(oid),
        };
    }

    /// Moves HEAD's branch (or detached HEAD) to `oid`.
    pub(crate) fn move_head(&self, oid: &str) {
        self.m().move_head(oid);
    }

    /// Sets a ref (label or id).
    pub(crate) fn set_ref(&self, name: &str, at: &str) {
        let oid = self.oid(at);
        self.m().refs.insert(name.to_owned(), oid);
    }

    /// The value of a ref.
    pub(crate) fn ref_oid(&self, name: &str) -> Option<String> {
        self.m().refs.get(name).cloned()
    }

    /// Every ref.
    pub(crate) fn refs(&self) -> BTreeMap<String, String> {
        self.m().refs.clone()
    }

    /// HEAD.
    pub(crate) fn head(&self) -> FakeHead {
        self.m().head.clone()
    }

    /// The mutating calls so far.
    pub(crate) fn calls(&self) -> Vec<String> {
        self.m().calls.clone()
    }

    /// Forgets the calls so far (TS `r.calls.length = 0`).
    pub(crate) fn clear_calls(&self) {
        self.m().calls.clear();
    }

    /// The calls of `method` so far, reads included.
    pub(crate) fn count(&self, method: &str) -> usize {
        self.m().counts.get(method).copied().unwrap_or(0)
    }

    /// The next call of `method` fails with `error`.
    pub(crate) fn fail_next(&self, method: &str, error: AppError) {
        self.m()
            .failures
            .entry(method.to_owned())
            .or_default()
            .push_back(error);
    }

    /// The `n`-th call of `method` from now (1-based) fails with `error`.
    pub(crate) fn fail_nth(&self, method: &str, n: usize, error: AppError) {
        let mut m = self.m();
        let now = m.counts.get(method).copied().unwrap_or(0);
        m.nth
            .entry(method.to_owned())
            .or_default()
            .push((now + n, error));
    }

    /// A session view over the model: a real unregistered session (lock, caches, refresh not
    /// started) over the fake engine; the same one every time.
    pub(crate) fn session(&self) -> Arc<RepositorySession> {
        Arc::clone(self.session.get_or_init(|| self.open_session()))
    }

    fn open_session(&self) -> Arc<RepositorySession> {
        let info = self.shared.info.clone();
        let clock = FakeClock::new();
        let ports = Arc::new(FakePorts(Arc::clone(&self.shared)));
        let model = InMemoryReadModel::new(
            &ScenarioBuilder::new()
                .commit("a", files(&[("a.txt", "a\n")]))
                .build(),
        );
        let read = model.engine();
        let mut engine = GitEngine::new(read, Arc::new(NoopDisposer));
        engine.discovery = ports.clone();
        engine.log = ports.clone();
        engine.refs = ports.clone();
        engine.status = ports.clone();
        engine.config = ports.clone();
        engine.reset = Some(ports.clone());
        engine.branch = Some(ports.clone());
        engine.tag = Some(ports.clone());
        engine.ref_update = Some(ports.clone());
        engine.working_tree = Some(ports);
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
            visibility: SessionVisibility::Visible,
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

    /// A command context over the model.
    pub(crate) fn ctx(&self) -> CommandContext {
        self.ctx_with(CancellationToken::new())
    }

    /// A command context with `cancel`.
    pub(crate) fn ctx_with(&self, cancel: CancellationToken) -> CommandContext {
        let session = self.session();
        let engine = command_engine(&session.engine);
        CommandContext::new(session, engine, cancel, |_| {}, |_| {})
    }

    /// Adds a local config entry.
    pub(crate) fn config_local(&self, key: &str, value: &str) {
        self.m().config.push(ConfigEntry {
            key: key.to_owned(),
            value: value.to_owned(),
            scope: ConfigScope::Local,
            origin: "file:.git/config".to_owned(),
        });
    }
}

/// A status entry (`index`/`worktree` codes as in porcelain v2).
pub(crate) fn status_entry(path: &str, index: StatusCode, worktree: StatusCode) -> StatusEntry {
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
        conflict: None,
        path_lossy: false,
    }
}

/// A conflicted path of `entry_type` (`bothModified`).
pub(crate) fn entry(path: &str, entry_type: ConflictEntryType) -> ConflictEntry {
    ConflictEntry {
        path: RepoRelativePath::parse(path).unwrap(),
        path_lossy: false,
        kind: ConflictKind::BothModified,
        entry_type,
        base: None,
        ours: None,
        theirs: None,
    }
}

/// A snapshot value for direct `undo`/`redo` calls (the rewrite handlers do not read it; TS
/// passes `{}`).
pub(crate) fn snap() -> RepoSnapshot {
    let oid = Oid::parse(&"0".repeat(40)).unwrap();
    RepoSnapshot {
        id: "snap".to_owned(),
        worktree: RepoPath::parse("/repo").unwrap(),
        head: HeadState {
            kind: HeadKind::Unborn,
            ref_name: None,
            oid: None,
        },
        refs: oid.clone(),
        refs_mode: gitaverse_app_commands::RefsMode::List,
        index_tree: None,
        index_captured: false,
        backup: None,
        backup_paths: Vec::new(),
        at: 0,
        commit: oid,
        warnings: Vec::new(),
    }
}
