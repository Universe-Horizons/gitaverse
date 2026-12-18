//! Shared fixtures of the `commands` module (feature `commands`), ported from
//! `packages/application/src/commands/__fixtures__`: [`FakeGit`] with [`FAKE_ROOT`] and
//! [`FAKE_GIT_DIR`] (`fake-git.ts`), [`make_harness`]/[`Harness`] (`harness.ts`) with the sample
//! handlers (`sample-handlers.ts`) and the file-backed document store of `file-store.ts`
//! ([`file_document_store`], on `gitaverse-adapter-os`'s JSON document store). Used by the tests
//! of `gitaverse-app-commands`, `-local`, `-remote` and `-signing`. Owner: the porter of
//! `gitaverse-app-commands`.
//!
//! Differences from TypeScript:
//!
//! - TS builds the session with `createTestSession`; this module opens it through a
//!   `RepositoryRegistry` over the fake (it predates the root `create_test_session` of this
//!   crate; moving onto it is a follow-up). The harness keeps the registry and a [`RecordingLogger`] installed as the
//!   thread's default subscriber (TS `session.logger`), so a [`Harness`] stays on its thread.
//! - TS `commands.int.test.ts` opens its session with the root `createTestSession` and
//!   `realGitEngineFactory`; [`open_real_session`] and [`real_git_engine`] predate those root
//!   items (now `create_test_session` and `real_git_engine_factory`) and stand in for them in
//!   the module tests that use them.
//! - TS tests spy on methods (`vi.spyOn`); the fake instead offers [`FakeGit::fail_nth`] (fail
//!   the n-th next call of a method) and [`FakeGit::on_call`] (observe calls in order).

#![allow(
    clippy::missing_panics_doc,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test fixtures: a broken fixture is a failed test"
)]

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CancellationClass, CommandCategory, CommandContext,
    CommandExecutor, CommandExecutorDeps, CommandHandler, CommandRegistry, CommandResult,
    CommandSpec, JournalEntry, OpEvent, OperationKind, OutputChunk, ParamIssue, Progress,
    RefsTouched, RunOptions, SnapshotStore, SnapshotStoreOptions, UndoBackupStrategy, UndoJournal,
    Warning, command_engine,
};
use gitaverse_app_session::{
    EngineFactory, OpenOptions, RefreshSchedulerOptions, RepoEvent, RepositoryRegistry,
    RepositoryRegistryDeps, RepositorySession, ResourceGovernor, ResourceGovernorOptions,
};
use gitaverse_domain::{
    Blob, BlobInfo, ChangeArea, Commit, CommitSummary, HeadKind, HeadState, ObjectFormat, Oid, Ref,
    RefName, RefObjectType, RepoId, RepoPath, RepoRelativePath, RepositoryInfo,
    RepositoryOperationState, Revspec, Signature, StatusCode, StatusEntry, StatusModes, TreeEntry,
    TreeEntryType, WorkingTreeStatus,
};
use gitaverse_git_fixtures::ObservableState;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Metrics, Release,
    Result, ResultStream,
};
use gitaverse_ports::{
    ApplyPatchOptions, BlobPort, BlobReadOptions, BranchCreateOptions, BranchDeleteOptions,
    BranchPort, BranchRenameOptions, CheckoutOptions, CheckoutTarget, CleanOptions, CommitLogPort,
    CommitQuery, ContainingRefKind, DocumentStorePort, ExpectedOld, FileSystemPort,
    FileWatcherPort, GitEngine, InitOptions, NoopDisposer, PathSelection, PathSides, Pathspec,
    ReadTreeOptions, RefEnrichField, RefListOptions, RefUpdatePort, RefsPort, RemoveOptions,
    RepositoryDiscoveryPort, ResetMode, ResetOptions, ResetPort, StatusOptions, StatusPort,
    TreeListing, UpdatableRef, UpstreamOptions, WorkingTreePort, WriteTreeOptions,
};
use gitaverse_testing::read_model::{
    InMemoryReadModel, ScenarioBuilder, ScenarioBuilderOptions, blob_oid, files,
};
use gitaverse_testing::{
    FakeClock, FakeFileWatcher, FakeMetrics, InMemoryDocumentStore, InMemoryFileSystem,
    RecordingLogger,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::subscriber::DefaultGuard;

/// The fake worktree root.
pub const FAKE_ROOT: &str = "/repo";

/// The repository id of a [`FakeGit`] (TS `fake-repo`); its read model answers for it too.
pub const FAKE_REPO_ID: &str = "fake-repo";

/// The fake (common) git dir.
pub const FAKE_GIT_DIR: &str = "/repo/.git";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn fake_error(code: ErrorCode, fallback: &'static str) -> AppError {
    AppError::new(code, Message::new("fake.error", fallback))
}

fn sha1_of(text: &[u8]) -> Oid {
    // Any stable 40-hex id works for trees and commits; the git blob id of the text is one.
    blob_oid(ObjectFormat::Sha1, text)
}

/// True when `path` is selected by `specs` (literal prefix match by path component).
fn selected(path: &str, specs: Option<&[Pathspec]>) -> bool {
    specs.is_none_or(|specs| {
        specs
            .iter()
            .any(|s| s.path == "." || path == s.path || path.starts_with(&format!("{}/", s.path)))
    })
}

fn rel(name: &str) -> RepoRelativePath {
    RepoRelativePath::parse(name).unwrap_or_else(|_| panic!("bad name {name}"))
}

/// An object of the fake object store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitObject {
    /// File contents.
    Blob(Vec<u8>),
    /// A tree, entries sorted by name.
    Tree(Vec<TreeEntry>),
    /// A commit.
    Commit {
        /// Its tree.
        tree: Oid,
        /// Its parents.
        parents: Vec<Oid>,
        /// Its message.
        message: String,
    },
}

/// An index entry of the fake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// The blob.
    pub oid: Oid,
    /// The mode (`100644`).
    pub mode: String,
}

/// HEAD of the fake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeHead {
    /// A symbolic ref to this branch (unborn when the ref does not exist).
    Branch(String),
    /// A detached commit.
    Detached(Oid),
}

struct FakeState {
    objects: HashMap<String, GitObject>,
    refs: BTreeMap<String, Oid>,
    head: FakeHead,
    index: BTreeMap<String, IndexEntry>,
    unmerged: bool,
    op_state: RepositoryOperationState,
    ignored: BTreeSet<String>,
    calls: Vec<String>,
    /// `(method, calls to let through first, code)`.
    failures: Vec<(String, usize, ErrorCode)>,
    tick: u64,
}

type CallObserver = Arc<dyn Fn(&str) + Send + Sync>;

struct FakeInner {
    info: RepositoryInfo,
    fs: Arc<InMemoryFileSystem>,
    state: Mutex<FakeState>,
    observers: Mutex<Vec<CallObserver>>,
    model: gitaverse_ports::ReadEngine,
}

/// Options of [`FakeGit::with_options`].
#[derive(Debug, Clone, Default)]
pub struct FakeGitOptions {
    /// A linked worktree: the git dir is `/repo/.git/worktrees/<name>`.
    pub worktree_name: Option<String>,
    /// A bare repository (no worktree).
    pub bare: bool,
}

/// An in-memory git for the command pipeline's unit and property tests: object store (real git
/// object ids for blobs; content hashes for trees and commits), refs, HEAD, index and a
/// worktree kept in an [`InMemoryFileSystem`]. It implements exactly the ports the pipeline and
/// the sample handlers use; the remaining read ports come from an [`InMemoryReadModel`].
///
/// Cloning shares the repository.
#[derive(Clone)]
pub struct FakeGit {
    inner: Arc<FakeInner>,
}

impl fmt::Debug for FakeGit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FakeGit")
            .field("git_dir", &self.inner.info.git_dir)
            .finish_non_exhaustive()
    }
}

impl Default for FakeGit {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeGit {
    /// The main worktree of `/repo` on branch `main` (unborn).
    pub fn new() -> Self {
        Self::with_options(&FakeGitOptions::default())
    }

    /// A fake with `opts`.
    pub fn with_options(opts: &FakeGitOptions) -> Self {
        let fs = Arc::new(InMemoryFileSystem::new());
        let git_dir = opts.worktree_name.as_ref().map_or_else(
            || FAKE_GIT_DIR.to_owned(),
            |n| format!("{FAKE_GIT_DIR}/worktrees/{n}"),
        );
        let info = RepositoryInfo {
            id: RepoId::parse(FAKE_REPO_ID).unwrap(),
            worktree: (!opts.bare).then(|| RepoPath::parse(FAKE_ROOT).unwrap()),
            git_dir: RepoPath::parse(&git_dir).unwrap(),
            common_dir: RepoPath::parse(FAKE_GIT_DIR).unwrap(),
            is_bare: opts.bare,
            is_shallow: false,
            object_format: ObjectFormat::Sha1,
        };
        fs.seed([
            (
                format!("{git_dir}/HEAD"),
                "ref: refs/heads/main\n".to_owned(),
            ),
            (format!("{FAKE_GIT_DIR}/config"), String::new()),
        ]);
        // The model answers only for its own repository id: it must be the fake's, or every
        // read through it (config, diff, graph, history) is `NotARepository`
        // (`testing.readModel.otherRepo`). TS builds it with the default `scenario-repo` id and
        // has the same defect (reported for a TS fix).
        let model = InMemoryReadModel::new(
            &ScenarioBuilder::with_options(ScenarioBuilderOptions {
                path: Some(FAKE_ROOT.to_owned()),
                id: Some(FAKE_REPO_ID.to_owned()),
                ..ScenarioBuilderOptions::default()
            })
            .commit("a", files(&[("a.txt", "a\n")]))
            .build(),
        )
        .engine();
        Self {
            inner: Arc::new(FakeInner {
                info,
                fs,
                state: Mutex::new(FakeState {
                    objects: HashMap::new(),
                    refs: BTreeMap::new(),
                    head: FakeHead::Branch("refs/heads/main".to_owned()),
                    index: BTreeMap::new(),
                    unmerged: false,
                    op_state: RepositoryOperationState::None,
                    ignored: BTreeSet::new(),
                    calls: Vec::new(),
                    failures: Vec::new(),
                    tick: 0,
                }),
                observers: Mutex::new(Vec::new()),
                model,
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, FakeState> {
        lock(&self.inner.state)
    }

    /// The repository.
    pub fn info(&self) -> &RepositoryInfo {
        &self.inner.info
    }

    /// The worktree and git dir files.
    pub fn fs(&self) -> &Arc<InMemoryFileSystem> {
        &self.inner.fs
    }

    /// Makes the next call of `method` (e.g. `refUpdate.writeTree`) fail with `code`.
    pub fn fail_next(&self, method: &str, code: ErrorCode) {
        self.fail_nth(method, 1, code);
    }

    /// Makes the `nth` next call of `method` (1: the next one) fail with `code` (TS
    /// `vi.spyOn(...).mockImplementation` counting calls).
    pub fn fail_nth(&self, method: &str, nth: usize, code: ErrorCode) {
        self.state()
            .failures
            .push((method.to_owned(), nth.saturating_sub(1), code));
    }

    /// Calls `observer` with every port method name, in call order.
    pub fn on_call(&self, observer: impl Fn(&str) + Send + Sync + 'static) {
        lock(&self.inner.observers).push(Arc::new(observer));
    }

    /// Method names in call order (`refUpdate.update`, ...).
    pub fn calls(&self) -> Vec<String> {
        self.state().calls.clone()
    }

    /// How many calls of `method` were made.
    pub fn count_calls(&self, method: &str) -> usize {
        self.state().calls.iter().filter(|c| *c == method).count()
    }

    // --- state accessors (TS public fields) ---------------------------------------------------

    /// The ref `name`.
    pub fn ref_oid(&self, name: &str) -> Option<Oid> {
        self.state().refs.get(name).cloned()
    }

    /// Whether the ref `name` exists.
    pub fn has_ref(&self, name: &str) -> bool {
        self.state().refs.contains_key(name)
    }

    /// Sets the ref `name` behind the pipeline's back.
    pub fn set_ref(&self, name: &str, oid: &Oid) {
        self.state().refs.insert(name.to_owned(), oid.clone());
    }

    /// Deletes the ref `name` behind the pipeline's back.
    pub fn delete_ref(&self, name: &str) {
        self.state().refs.remove(name);
    }

    /// Every ref.
    pub fn refs(&self) -> BTreeMap<String, Oid> {
        self.state().refs.clone()
    }

    /// HEAD.
    pub fn head(&self) -> FakeHead {
        self.state().head.clone()
    }

    /// Moves HEAD behind the pipeline's back.
    pub fn set_head(&self, head: FakeHead) {
        self.state().head = head;
    }

    /// The index.
    pub fn index(&self) -> BTreeMap<String, IndexEntry> {
        self.state().index.clone()
    }

    /// Makes `write-tree` fail with `Conflict` (and status report `U`).
    pub fn set_unmerged(&self, unmerged: bool) {
        self.state().unmerged = unmerged;
    }

    /// The in-progress operation status and `operationState` report.
    pub fn set_op_state(&self, state: RepositoryOperationState) {
        self.state().op_state = state;
    }

    /// Treats `path` (exact or directory prefix) as ignored.
    pub fn add_ignored(&self, path: &str) {
        self.state().ignored.insert(path.to_owned());
    }

    /// The object `oid`.
    pub fn object(&self, oid: &str) -> Option<GitObject> {
        self.state().objects.get(oid).cloned()
    }

    /// Removes the object `oid` (as `gc` would).
    pub fn delete_object(&self, oid: &str) {
        self.state().objects.remove(oid);
    }

    // --- object store -------------------------------------------------------------------------

    /// Stores a blob (its real git id).
    pub fn put_blob(&self, data: impl AsRef<[u8]>) -> Oid {
        put_blob(&mut self.state(), data.as_ref())
    }

    /// Stores a tree (entries sorted by name).
    pub fn put_tree(&self, entries: &[TreeEntry]) -> Oid {
        put_tree(&mut self.state(), entries)
    }

    /// Stores a commit (unique per call).
    pub fn put_commit(&self, tree: &Oid, parents: &[Oid], message: &str) -> Oid {
        put_commit(&mut self.state(), tree, parents, message)
    }

    /// Builds a commit of `files` on HEAD's branch (setup helper, not through the ports).
    pub fn commit_files(&self, files: &[(&str, &str)], message: &str) -> Oid {
        for (p, c) in files {
            self.inner.fs.seed_file(&format!("{FAKE_ROOT}/{p}"), c);
        }
        let mut st = self.state();
        for (p, c) in files {
            let oid = put_blob(&mut st, c.as_bytes());
            st.index.insert(
                (*p).to_owned(),
                IndexEntry {
                    oid,
                    mode: "100644".to_owned(),
                },
            );
        }
        let index = st.index.clone();
        let tree = tree_from_files(&mut st, &index);
        let parent = head_oid(&st);
        let parents: Vec<Oid> = parent.into_iter().collect();
        let oid = put_commit(&mut st, &tree, &parents, message);
        match st.head.clone() {
            FakeHead::Branch(r) => {
                st.refs.insert(r, oid.clone());
            }
            FakeHead::Detached(_) => st.head = FakeHead::Detached(oid.clone()),
        }
        oid
    }

    /// The commit HEAD points at.
    pub fn head_oid(&self) -> Option<Oid> {
        head_oid(&self.state())
    }

    /// Flattened files (path → blob) of a tree.
    pub fn flatten(&self, tree: &Oid) -> BTreeMap<String, IndexEntry> {
        flatten(&self.state(), tree, "")
    }

    /// Worktree files (relative path → bytes), excluding `.git`.
    pub fn worktree_files(&self) -> BTreeMap<String, Vec<u8>> {
        worktree_files(&self.inner.fs)
    }

    /// The same four facts `observable_state` reports for a real repository.
    pub fn observable(&self) -> ObservableState {
        let files = self.worktree_files();
        let mut st = self.state();
        let head = match &st.head {
            FakeHead::Detached(oid) => gitaverse_git_fixtures::HeadState {
                kind: gitaverse_git_fixtures::HeadKind::Detached,
                ref_name: None,
                oid: Some(oid.as_str().to_owned()),
            },
            FakeHead::Branch(r) => match st.refs.get(r) {
                Some(oid) => gitaverse_git_fixtures::HeadState::branch(r.clone(), oid.as_str()),
                None => gitaverse_git_fixtures::HeadState {
                    kind: gitaverse_git_fixtures::HeadKind::Unborn,
                    ref_name: Some(r.clone()),
                    oid: None,
                },
            },
        };
        let refs: BTreeMap<String, String> = st
            .refs
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().to_owned()))
            .collect();
        let index: Vec<String> = st
            .index
            .iter()
            .map(|(p, x)| format!("{} {} 0\t{p}", x.mode, x.oid))
            .collect();
        let mut tracked = BTreeMap::new();
        let paths: Vec<String> = st.index.keys().cloned().collect();
        for p in paths {
            if let Some(data) = files.get(&p) {
                tracked.insert(p, put_blob(&mut st, data).into_string());
            }
        }
        ObservableState {
            head,
            refs,
            index,
            tracked_hashes: tracked,
        }
    }

    /// The engine over this fake (shares the repository).
    pub fn engine(&self) -> GitEngine {
        let port = Arc::new(FakePorts {
            inner: Arc::clone(&self.inner),
        });
        let model = &self.inner.model;
        GitEngine {
            capabilities: model.capabilities.clone(),
            discovery: Arc::clone(&port) as Arc<dyn RepositoryDiscoveryPort>,
            graph: Arc::clone(&model.graph),
            log: Arc::clone(&port) as Arc<dyn CommitLogPort>,
            refs: Arc::clone(&port) as Arc<dyn RefsPort>,
            status: Arc::clone(&port) as Arc<dyn StatusPort>,
            diff: Arc::clone(&model.diff),
            blob: Arc::clone(&port) as Arc<dyn BlobPort>,
            history: Arc::clone(&model.history),
            config: Arc::clone(&model.config),
            working_tree: Some(Arc::clone(&port) as Arc<dyn WorkingTreePort>),
            commit: None,
            branch: Some(Arc::clone(&port) as Arc<dyn BranchPort>),
            tag: None,
            stash: None,
            reset: Some(Arc::clone(&port) as Arc<dyn ResetPort>),
            revert: None,
            ref_update: Some(Arc::clone(&port) as Arc<dyn RefUpdatePort>),
            worktree: None,
            submodule: None,
            hooks: None,
            maintenance: None,
            disposer: Arc::new(NoopDisposer),
        }
    }
}

fn put_blob(st: &mut FakeState, data: &[u8]) -> Oid {
    let oid = blob_oid(ObjectFormat::Sha1, data);
    st.objects
        .insert(oid.as_str().to_owned(), GitObject::Blob(data.to_vec()));
    oid
}

fn put_tree(st: &mut FakeState, entries: &[TreeEntry]) -> Oid {
    let mut sorted = entries.to_vec();
    sorted.sort_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
    let text: Vec<String> = sorted
        .iter()
        .map(|x| {
            let t = match x.entry_type {
                TreeEntryType::Blob => "blob",
                TreeEntryType::Tree => "tree",
                TreeEntryType::Commit => "commit",
            };
            format!("{} {t} {}\t{}", x.mode, x.oid, x.path)
        })
        .collect();
    let oid = sha1_of(format!("tree\n{}", text.join("\n")).as_bytes());
    st.objects
        .insert(oid.as_str().to_owned(), GitObject::Tree(sorted));
    oid
}

fn put_commit(st: &mut FakeState, tree: &Oid, parents: &[Oid], message: &str) -> Oid {
    st.tick += 1;
    let parents_text: Vec<&str> = parents.iter().map(Oid::as_str).collect();
    let oid = sha1_of(
        format!(
            "commit\n{tree}\n{}\n{}\n{message}",
            parents_text.join(" "),
            st.tick
        )
        .as_bytes(),
    );
    st.objects.insert(
        oid.as_str().to_owned(),
        GitObject::Commit {
            tree: tree.clone(),
            parents: parents.to_vec(),
            message: message.to_owned(),
        },
    );
    oid
}

fn head_oid(st: &FakeState) -> Option<Oid> {
    match &st.head {
        FakeHead::Branch(r) => st.refs.get(r).cloned(),
        FakeHead::Detached(oid) => Some(oid.clone()),
    }
}

fn flatten(st: &FakeState, tree: &Oid, prefix: &str) -> BTreeMap<String, IndexEntry> {
    let mut out = BTreeMap::new();
    let Some(GitObject::Tree(entries)) = st.objects.get(tree.as_str()) else {
        return out;
    };
    for x in entries {
        let path = if prefix.is_empty() {
            x.path.as_str().to_owned()
        } else {
            format!("{prefix}/{}", x.path)
        };
        if x.entry_type == TreeEntryType::Tree {
            out.extend(flatten(st, &x.oid, &path));
        } else {
            out.insert(
                path,
                IndexEntry {
                    oid: x.oid.clone(),
                    mode: x.mode.clone(),
                },
            );
        }
    }
    out
}

fn worktree_files(fs: &InMemoryFileSystem) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let prefix = format!("{FAKE_ROOT}/");
    for f in fs.list() {
        if f.kind != gitaverse_ports::FileKind::File {
            continue;
        }
        let Some(rel) = f.path.strip_prefix(&prefix) else {
            continue;
        };
        // Git never reports anything inside a `.git` directory (ours or a nested repository's).
        if rel.split('/').any(|s| s == ".git") {
            continue;
        }
        if let Some(data) = fs.peek(&f.path) {
            out.insert(rel.to_owned(), data);
        }
    }
    out
}

#[derive(Default)]
struct Dir {
    files: BTreeMap<String, IndexEntry>,
    dirs: BTreeMap<String, Dir>,
}

fn write_dir(st: &mut FakeState, d: &Dir) -> Oid {
    let mut entries = Vec::new();
    for (n, sub) in &d.dirs {
        let oid = write_dir(st, sub);
        entries.push(TreeEntry {
            path: rel(n),
            mode: "040000".to_owned(),
            entry_type: TreeEntryType::Tree,
            oid,
            size: None,
        });
    }
    for (n, x) in &d.files {
        entries.push(TreeEntry {
            path: rel(n),
            mode: x.mode.clone(),
            entry_type: TreeEntryType::Blob,
            oid: x.oid.clone(),
            size: None,
        });
    }
    put_tree(st, &entries)
}

fn tree_from_files(st: &mut FakeState, files: &BTreeMap<String, IndexEntry>) -> Oid {
    let mut root = Dir::default();
    for (path, x) in files {
        let mut parts: Vec<&str> = path.split('/').collect();
        let last = parts.pop().unwrap_or(path);
        let mut d = &mut root;
        for part in parts {
            d = d.dirs.entry(part.to_owned()).or_default();
        }
        d.files.insert(last.to_owned(), x.clone());
    }
    write_dir(st, &root)
}

/// The ports of a [`FakeGit`].
struct FakePorts {
    inner: Arc<FakeInner>,
}

impl FakePorts {
    fn state(&self) -> MutexGuard<'_, FakeState> {
        lock(&self.inner.state)
    }

    /// Records the call, notifies observers and returns a scripted failure.
    fn fail(&self, method: &str) -> Option<AppError> {
        let failure = {
            let mut st = self.state();
            st.calls.push(method.to_owned());
            let i = st.failures.iter().position(|(m, _, _)| m == method);
            match i {
                None => None,
                Some(i) if st.failures[i].1 > 0 => {
                    st.failures[i].1 -= 1;
                    None
                }
                Some(i) => Some(st.failures.remove(i).2),
            }
        };
        let observers: Vec<CallObserver> = lock(&self.inner.observers).clone();
        for o in observers {
            o(method);
        }
        failure.map(|code| fake_error(code, "scripted failure"))
    }

    fn resolve(st: &FakeState, rev: &str) -> Option<Oid> {
        if rev == "HEAD" {
            return head_oid(st);
        }
        if rev.len() == 40
            && rev.bytes().all(|b| b.is_ascii_hexdigit())
            && st.objects.contains_key(rev)
        {
            return Oid::parse(rev).ok();
        }
        st.refs
            .get(rev)
            .or_else(|| st.refs.get(&format!("refs/heads/{rev}")))
            .cloned()
    }

    fn tree_of(st: &FakeState, rev: &str) -> Option<Oid> {
        let oid = Self::resolve(st, rev)?;
        match st.objects.get(oid.as_str()) {
            Some(GitObject::Commit { tree, .. }) => Some(tree.clone()),
            Some(GitObject::Tree(_)) => Some(oid),
            _ => None,
        }
    }

    fn write_worktree(&self, files: &BTreeMap<String, IndexEntry>, paths: Option<&[Pathspec]>) {
        let writes: Vec<(String, Vec<u8>)> = {
            let st = self.state();
            files
                .iter()
                .filter(|(p, _)| selected(p, paths))
                .filter_map(|(p, x)| match st.objects.get(x.oid.as_str()) {
                    Some(GitObject::Blob(data)) => Some((format!("{FAKE_ROOT}/{p}"), data.clone())),
                    _ => None,
                })
                .collect()
        };
        for (path, data) in writes {
            self.inner.fs.seed_file(&path, data);
        }
    }

    fn status_entries(&self, opts: &StatusOptions) -> Vec<StatusEntry> {
        let work = worktree_files(&self.inner.fs);
        let mut st = self.state();
        let head_files = match Self::tree_of(&st, "HEAD") {
            Some(tree) if head_oid(&st).is_some() => flatten(&st, &tree, ""),
            _ => BTreeMap::new(),
        };
        let all: BTreeSet<String> = head_files
            .keys()
            .chain(st.index.keys())
            .chain(work.keys())
            .cloned()
            .collect();
        let specs = (!opts.paths.is_empty()).then_some(opts.paths.as_slice());
        let mut out = Vec::new();
        for path in all {
            if !selected(&path, specs) {
                continue;
            }
            let in_head = head_files.get(&path).cloned();
            let in_index = st.index.get(&path).cloned();
            let in_work = work.get(&path).cloned();
            let w_oid = in_work.as_ref().map(|data| put_blob(&mut st, data));
            let (code_x, code_y) = if in_index.is_none() && in_head.is_none() {
                let ignored = st
                    .ignored
                    .iter()
                    .any(|g| path == *g || path.starts_with(&format!("{g}/")));
                if ignored {
                    if !opts.ignored {
                        continue;
                    }
                    (StatusCode::Ignored, StatusCode::Ignored)
                } else {
                    if opts.untracked == gitaverse_domain::UntrackedMode::No {
                        continue;
                    }
                    (StatusCode::Untracked, StatusCode::Untracked)
                }
            } else {
                let cx = match (&in_index, &in_head) {
                    (None, _) => StatusCode::Deleted,
                    (Some(_), None) => StatusCode::Added,
                    (Some(ix), Some(hx)) if hx.oid == ix.oid => StatusCode::Unmodified,
                    _ => StatusCode::Modified,
                };
                let cy = match (&in_index, &w_oid) {
                    (None, _) => StatusCode::Unmodified,
                    (Some(_), None) => StatusCode::Deleted,
                    (Some(ix), Some(wx)) if *wx == ix.oid => StatusCode::Unmodified,
                    _ => StatusCode::Modified,
                };
                if cx == StatusCode::Unmodified && cy == StatusCode::Unmodified {
                    continue;
                }
                (cx, cy)
            };
            let Ok(parsed) = RepoRelativePath::parse(&path) else {
                continue;
            };
            let unmerged = st.unmerged;
            out.push(StatusEntry {
                path: parsed,
                orig_path: None,
                index: if unmerged {
                    StatusCode::Unmerged
                } else {
                    code_x
                },
                worktree: if unmerged {
                    StatusCode::Unmerged
                } else {
                    code_y
                },
                submodule: None,
                modes: StatusModes {
                    head: in_head.map_or_else(|| "000000".to_owned(), |e| e.mode),
                    index: in_index.map_or_else(|| "000000".to_owned(), |e| e.mode),
                    worktree: if in_work.is_none() {
                        "000000"
                    } else {
                        "100644"
                    }
                    .to_owned(),
                },
                conflict: None,
                path_lossy: false,
            });
        }
        out
    }
}

fn ready<'a, T: Send + 'a>(r: Result<T>) -> BoxFuture<'a, Result<T>> {
    Box::pin(std::future::ready(r))
}

fn unsupported(method: &'static str) -> AppError {
    fake_error(ErrorCode::Unsupported, method)
}

impl RepositoryDiscoveryPort for FakePorts {
    fn discover<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        let r = match self.fail("discovery.discover") {
            Some(e) => Err(e),
            None => Ok(self.inner.info.clone()),
        };
        ready(r)
    }

    fn head<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        if let Some(e) = self.fail("discovery.head") {
            return ready(Err(e));
        }
        let st = self.state();
        let head = match &st.head {
            FakeHead::Detached(oid) => HeadState {
                kind: HeadKind::Detached,
                ref_name: None,
                oid: Some(oid.clone()),
            },
            FakeHead::Branch(r) => {
                let oid = st.refs.get(r).cloned();
                HeadState {
                    kind: if oid.is_some() {
                        HeadKind::Branch
                    } else {
                        HeadKind::Unborn
                    },
                    ref_name: RefName::parse(r).ok(),
                    oid,
                }
            }
        };
        ready(Ok(head))
    }

    fn operation_state<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryOperationState>> {
        let r = match self.fail("discovery.operationState") {
            Some(e) => Err(e),
            None => Ok(self.state().op_state.clone()),
        };
        ready(r)
    }

    fn init<'a>(
        &'a self,
        _path: &'a Path,
        _init: &'a InitOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        let e = self
            .fail("discovery.init")
            .unwrap_or_else(|| unsupported("init"));
        ready(Err(e))
    }
}

impl RefsPort for FakePorts {
    fn list<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        list: &'a RefListOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        if let Some(e) = self.fail("refs.list") {
            return ready(Err(e));
        }
        let st = self.state();
        let pats = &list.patterns;
        let mut out = Vec::new();
        for (name, oid) in &st.refs {
            if name.starts_with("refs/gitaverse/") {
                continue;
            }
            if !pats.is_empty()
                && !pats.iter().any(|p| {
                    name == p
                        || name.starts_with(&if p.ends_with('/') {
                            p.clone()
                        } else {
                            format!("{p}/")
                        })
                })
            {
                continue;
            }
            let Ok(ref_name) = RefName::parse(name) else {
                continue;
            };
            out.push(Ref {
                name: ref_name,
                oid: oid.clone(),
                object_type: RefObjectType::Commit,
                peeled: None,
                is_head: matches!(&st.head, FakeHead::Branch(r) if r == name),
                upstream: None,
                upstream_remote: None,
                track: None,
                worktree_path: None,
                annotation: None,
                ahead_behind_head: None,
            });
        }
        ready(Ok(out))
    }

    fn enrich<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _refs: &'a [RefName],
        _fields: &'a [RefEnrichField],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        let r = self.fail("refs.enrich").map_or(Ok(Vec::new()), Err);
        ready(r)
    }

    fn stashes<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<gitaverse_domain::StashRef>>> {
        let r = self.fail("refs.stashes").map_or(Ok(Vec::new()), Err);
        ready(r)
    }
}

impl CommitLogPort for FakePorts {
    fn commit<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        oid: &'a Oid,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Commit>> {
        if let Some(e) = self.fail("log.commit") {
            return ready(Err(e));
        }
        let st = self.state();
        let Some(GitObject::Commit {
            tree,
            parents,
            message,
        }) = st.objects.get(oid.as_str())
        else {
            return ready(Err(fake_error(ErrorCode::NotFound, "no such commit")));
        };
        let (subject, body) = match message.find('\n') {
            None => (message.clone(), String::new()),
            Some(nl) => {
                let rest = &message[nl + 1..];
                (
                    message[..nl].to_owned(),
                    rest.strip_prefix('\n').unwrap_or(rest).to_owned(),
                )
            }
        };
        let sig = Signature {
            name: "Fake".to_owned(),
            email: "fake@example.com".to_owned(),
            time: 0,
            offset_minutes: 0,
        };
        ready(Ok(Commit {
            oid: oid.clone(),
            tree: tree.clone(),
            parents: parents.clone(),
            author: sig.clone(),
            committer: sig,
            subject,
            body,
            signature: None,
            trailers: None,
        }))
    }

    fn commits<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Commit>>> {
        self.inner.model.log.commits(repo, oids, opts)
    }

    fn search(
        &self,
        repo: &RepositoryInfo,
        query: &CommitQuery,
        opts: &CallOptions,
    ) -> ResultStream<CommitSummary> {
        self.inner.model.log.search(repo, query, opts)
    }

    fn rev_parse<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        if let Some(e) = self.fail("log.revParse") {
            return ready(Err(e));
        }
        let r = Self::resolve(&self.state(), rev.as_str())
            .ok_or_else(|| fake_error(ErrorCode::UnknownRevision, "unknown revision"));
        ready(r)
    }

    fn merge_base<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        self.inner.model.log.merge_base(repo, a, b, opts)
    }

    fn is_ancestor<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<bool>> {
        self.inner.model.log.is_ancestor(repo, a, b, opts)
    }

    fn containing_refs<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        kind: ContainingRefKind,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RefName>>> {
        self.inner.model.log.containing_refs(repo, oid, kind, opts)
    }
}

impl BlobPort for FakePorts {
    fn read<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        _read: &'a BlobReadOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Blob>> {
        if let Some(e) = self.fail("blob.read") {
            return ready(Err(e));
        }
        let st = self.state();
        let Some(tree) = Self::tree_of(&st, rev.as_str()) else {
            return ready(Err(fake_error(
                ErrorCode::UnknownRevision,
                "unknown revision",
            )));
        };
        let files = flatten(&st, &tree, "");
        let Some(x) = files.get(path.as_str()) else {
            return ready(Err(fake_error(ErrorCode::NotFound, "no such path")));
        };
        let Some(GitObject::Blob(data)) = st.objects.get(x.oid.as_str()) else {
            return ready(Err(fake_error(ErrorCode::NotFound, "no such path")));
        };
        let size = data.len() as u64;
        ready(Ok(Blob {
            oid: x.oid.clone(),
            size,
            bytes: data.clone(),
            truncated: false,
            info: BlobInfo {
                size,
                is_binary: false,
                mime: None,
            },
        }))
    }

    fn info<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BlobInfo>> {
        self.inner.model.blob.info(repo, rev, path, opts)
    }

    fn ls_tree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        _path: Option<&'a RepoRelativePath>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        if let Some(e) = self.fail("blob.lsTree") {
            return ready(Err(e));
        }
        let st = self.state();
        let entries =
            Self::tree_of(&st, rev.as_str()).and_then(|t| match st.objects.get(t.as_str()) {
                Some(GitObject::Tree(entries)) => Some(entries.clone()),
                _ => None,
            });
        ready(entries.ok_or_else(|| fake_error(ErrorCode::UnknownRevision, "unknown revision")))
    }

    fn ls_tree_recursive<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        limit: Option<usize>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<TreeListing>> {
        if let Some(e) = self.fail("blob.lsTreeRecursive") {
            return ready(Err(e));
        }
        if let Err(e) = opts.cancel.check() {
            return ready(Err(e));
        }
        let st = self.state();
        let Some(tree) = Self::tree_of(&st, rev.as_str()) else {
            return ready(Err(fake_error(
                ErrorCode::UnknownRevision,
                "unknown revision",
            )));
        };
        // `flatten` is keyed by path, so it is already in bytewise order.
        let files = flatten(&st, &tree, "");
        let truncated = limit.is_some_and(|n| files.len() > n);
        let mut entries = Vec::new();
        for (path, x) in files.into_iter().take(limit.unwrap_or(usize::MAX)) {
            let path = match RepoRelativePath::parse(&path) {
                Ok(p) => p,
                Err(e) => return ready(Err(e)),
            };
            let (entry_type, size) = match st.objects.get(x.oid.as_str()) {
                Some(GitObject::Blob(data)) => (TreeEntryType::Blob, Some(data.len() as u64)),
                _ if x.mode == "160000" => (TreeEntryType::Commit, None),
                _ => (TreeEntryType::Blob, None),
            };
            entries.push(TreeEntry {
                path,
                mode: x.mode,
                entry_type,
                oid: x.oid,
                size,
            });
        }
        ready(Ok(TreeListing::sorted(entries, truncated)))
    }
}

impl StatusPort for FakePorts {
    fn status<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        if let Some(e) = self.fail("status.status") {
            return ready(Err(e));
        }
        let entries = self.status_entries(status);
        let operation = self.state().op_state.clone();
        ready(Ok(WorkingTreeStatus {
            head: HeadState {
                kind: HeadKind::Unborn,
                ref_name: None,
                oid: None,
            },
            upstream: None,
            entries,
            stash_count: None,
            operation,
            untracked_mode: status.untracked,
            truncated: false,
        }))
    }
}

impl RefUpdatePort for FakePorts {
    fn update<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        name: &'a UpdatableRef,
        new_oid: &'a Oid,
        expected_old: &'a ExpectedOld,
        _reason: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.fail("refUpdate.update") {
            return ready(Err(e));
        }
        let mut st = self.state();
        let target: Option<String> = match name {
            UpdatableRef::Head => match &st.head {
                FakeHead::Branch(r) => Some(r.clone()),
                FakeHead::Detached(_) => None,
            },
            UpdatableRef::Ref(r) => Some(r.as_str().to_owned()),
        };
        let current = match &target {
            None => head_oid(&st),
            Some(r) => st.refs.get(r).cloned(),
        };
        match expected_old {
            ExpectedOld::MustNotExist if current.is_some() => {
                return ready(Err(fake_error(ErrorCode::PreconditionFailed, "exists")));
            }
            ExpectedOld::Oid(old) if current.as_ref() != Some(old) => {
                return ready(Err(fake_error(
                    ErrorCode::PreconditionFailed,
                    "ref changed",
                )));
            }
            _ => {}
        }
        match target {
            None => st.head = FakeHead::Detached(new_oid.clone()),
            Some(r) => {
                st.refs.insert(r, new_oid.clone());
            }
        }
        ready(Ok(()))
    }

    fn delete<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        name: &'a RefName,
        expected_old: Option<&'a Oid>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.fail("refUpdate.delete") {
            return ready(Err(e));
        }
        let mut st = self.state();
        let current = st.refs.get(name.as_str()).cloned();
        if let Some(old) = expected_old
            && current.as_ref() != Some(old)
        {
            return ready(Err(fake_error(
                ErrorCode::PreconditionFailed,
                "ref changed",
            )));
        }
        st.refs.remove(name.as_str());
        ready(Ok(()))
    }

    fn symbolic_update<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _name: &'a UpdatableRef,
        target: &'a RefName,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.fail("refUpdate.symbolicUpdate") {
            return ready(Err(e));
        }
        self.state().head = FakeHead::Branch(target.as_str().to_owned());
        ready(Ok(()))
    }

    fn write_tree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _write: &'a WriteTreeOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        if let Some(e) = self.fail("refUpdate.writeTree") {
            return ready(Err(e));
        }
        let mut st = self.state();
        if st.unmerged {
            return ready(Err(fake_error(ErrorCode::Conflict, "unmerged")));
        }
        let index = st.index.clone();
        ready(Ok(tree_from_files(&mut st, &index)))
    }

    fn read_tree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        treeish: &'a Revspec,
        _read: &'a ReadTreeOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.fail("refUpdate.readTree") {
            return ready(Err(e));
        }
        let mut st = self.state();
        let Some(tree) = Self::tree_of(&st, treeish.as_str()) else {
            return ready(Err(fake_error(ErrorCode::UnknownRevision, "unknown tree")));
        };
        st.index = flatten(&st, &tree, "");
        st.unmerged = false;
        ready(Ok(()))
    }

    fn commit_tree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        tree: &'a Oid,
        parents: &'a [Oid],
        message: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        if let Some(e) = self.fail("refUpdate.commitTree") {
            return ready(Err(e));
        }
        ready(Ok(put_commit(&mut self.state(), tree, parents, message)))
    }

    fn mktree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        entries: &'a [TreeEntry],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        if let Some(e) = self.fail("refUpdate.mktree") {
            return ready(Err(e));
        }
        ready(Ok(put_tree(&mut self.state(), entries)))
    }

    fn hash_object<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        data: &'a [u8],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        if let Some(e) = self.fail("refUpdate.hashObject") {
            return ready(Err(e));
        }
        ready(Ok(put_blob(&mut self.state(), data)))
    }

    fn update_index_refresh<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let r = self
            .fail("refUpdate.updateIndexRefresh")
            .map_or(Ok(()), Err);
        ready(r)
    }
}

impl WorkingTreePort for FakePorts {
    fn stage<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        paths: &'a PathSelection,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.fail("workingTree.stage") {
            return ready(Err(e));
        }
        let specs = match paths {
            PathSelection::All => None,
            PathSelection::Paths(p) => Some(p.as_slice()),
        };
        let work = worktree_files(&self.inner.fs);
        let mut st = self.state();
        for (p, data) in &work {
            if selected(p, specs) {
                let oid = put_blob(&mut st, data);
                let mode = st
                    .index
                    .get(p)
                    .map_or_else(|| "100644".to_owned(), |x| x.mode.clone());
                st.index.insert(p.clone(), IndexEntry { oid, mode });
            }
        }
        let gone: Vec<String> = st
            .index
            .keys()
            .filter(|p| selected(p, specs) && !work.contains_key(*p))
            .cloned()
            .collect();
        for p in gone {
            st.index.remove(&p);
        }
        ready(Ok(()))
    }

    fn unstage<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _paths: &'a PathSelection,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let e = self
            .fail("workingTree.unstage")
            .unwrap_or_else(|| unsupported("workingTree.unstage"));
        ready(Err(e))
    }

    fn apply_patch<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _patch: &'a str,
        _apply: &'a ApplyPatchOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let e = self
            .fail("workingTree.applyPatch")
            .unwrap_or_else(|| unsupported("workingTree.applyPatch"));
        ready(Err(e))
    }

    fn discard<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        paths: &'a [Pathspec],
        _sides: &'a PathSides,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.fail("workingTree.discard") {
            return ready(Err(e));
        }
        let index = self.state().index.clone();
        self.write_worktree(&index, Some(paths));
        ready(Ok(()))
    }

    fn clean<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _paths: Option<&'a [Pathspec]>,
        _clean: &'a CleanOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RepoRelativePath>>> {
        let e = self
            .fail("workingTree.clean")
            .unwrap_or_else(|| unsupported("workingTree.clean"));
        ready(Err(e))
    }

    fn restore<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        paths: &'a [Pathspec],
        sides: &'a PathSides,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.fail("workingTree.restore") {
            return ready(Err(e));
        }
        let files = {
            let st = self.state();
            let Some(tree) = Self::tree_of(&st, rev.as_str()) else {
                return ready(Err(fake_error(
                    ErrorCode::UnknownRevision,
                    "unknown revision",
                )));
            };
            flatten(&st, &tree, "")
        };
        for s in paths {
            if !files
                .keys()
                .any(|p| selected(p, Some(std::slice::from_ref(s))))
            {
                return ready(Err(fake_error(
                    ErrorCode::NotFound,
                    "pathspec did not match",
                )));
            }
        }
        if sides.worktree {
            self.write_worktree(&files, Some(paths));
        }
        if sides.staged {
            let mut st = self.state();
            for (p, x) in &files {
                if selected(p, Some(paths)) {
                    st.index.insert(p.clone(), x.clone());
                }
            }
        }
        ready(Ok(()))
    }

    fn remove_from_index<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _paths: &'a [Pathspec],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let e = self
            .fail("workingTree.removeFromIndex")
            .unwrap_or_else(|| unsupported("workingTree.removeFromIndex"));
        ready(Err(e))
    }
}

impl ResetPort for FakePorts {
    fn reset<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        reset: &'a ResetOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if let Some(e) = self.fail("reset.reset") {
                return Err(e);
            }
            let (files, removed) = {
                let mut st = self.state();
                let target = Self::resolve(&st, reset.target.as_str());
                let tree = target.as_ref().and_then(|t| Self::tree_of(&st, t.as_str()));
                let (Some(target), Some(tree)) = (target, tree) else {
                    return Err(fake_error(ErrorCode::UnknownRevision, "unknown revision"));
                };
                match st.head.clone() {
                    FakeHead::Branch(r) => {
                        st.refs.insert(r, target);
                    }
                    FakeHead::Detached(_) => st.head = FakeHead::Detached(target),
                }
                if reset.mode == ResetMode::Soft {
                    return Ok(());
                }
                let files = flatten(&st, &tree, "");
                let removed: Vec<String> = st
                    .index
                    .keys()
                    .filter(|p| !files.contains_key(*p))
                    .cloned()
                    .collect();
                st.index = files.clone();
                if reset.mode != ResetMode::Hard {
                    return Ok(());
                }
                (files, removed)
            };
            for p in removed {
                self.inner
                    .fs
                    .remove(
                        &PathBuf::from(format!("{FAKE_ROOT}/{p}")),
                        &RemoveOptions { recursive: false },
                        opts,
                    )
                    .await?;
            }
            self.write_worktree(&files, None);
            Ok(())
        })
    }
}

impl BranchPort for FakePorts {
    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _create: &'a BranchCreateOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        let e = self
            .fail("branch.create")
            .unwrap_or_else(|| unsupported("branch.create"));
        ready(Err(e))
    }

    fn delete<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _delete: &'a BranchDeleteOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let e = self
            .fail("branch.delete")
            .unwrap_or_else(|| unsupported("branch.delete"));
        ready(Err(e))
    }

    fn rename<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _rename: &'a BranchRenameOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        let e = self
            .fail("branch.rename")
            .unwrap_or_else(|| unsupported("branch.rename"));
        ready(Err(e))
    }

    fn checkout<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        checkout: &'a CheckoutOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        if let Some(e) = self.fail("branch.checkout") {
            return ready(Err(e));
        }
        let target = match &checkout.target {
            CheckoutTarget::Rev(r) => r.as_str().to_owned(),
            CheckoutTarget::Ref(r) => r.as_str().to_owned(),
        };
        let index = {
            let mut st = self.state();
            let oid = Self::resolve(&st, &target);
            let tree = oid.as_ref().and_then(|o| Self::tree_of(&st, o.as_str()));
            let (Some(oid), Some(tree)) = (oid, tree) else {
                return ready(Err(fake_error(ErrorCode::UnknownRevision, "unknown")));
            };
            st.head = FakeHead::Detached(oid.clone());
            st.index = flatten(&st, &tree, "");
            st.index.clone()
        };
        self.write_worktree(&index, None);
        let oid = self.inner.state.lock().ok().and_then(|st| head_oid(&st));
        ready(Ok(HeadState {
            kind: HeadKind::Detached,
            ref_name: None,
            oid,
        }))
    }

    fn set_upstream<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _upstream: &'a UpstreamOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let e = self
            .fail("branch.setUpstream")
            .unwrap_or_else(|| unsupported("branch.setUpstream"));
        ready(Err(e))
    }
}

/// Decodes bytes as UTF-8 (test helper, TS `text`).
pub fn text(bytes: Option<Vec<u8>>) -> Option<String> {
    bytes.map(|b| String::from_utf8_lossy(&b).into_owned())
}

// --- sample handlers -----------------------------------------------------------------------------

fn bad(code: ErrorCode, fallback: &'static str) -> AppError {
    let key = if code == ErrorCode::NotFound {
        "sample.NotFound"
    } else {
        "sample.PreconditionFailed"
    };
    AppError::new(code, Message::new(key, fallback))
}

fn name_issues(name: &str) -> Vec<ParamIssue> {
    let mut chars = name.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '/' || c == '-');
    if ok {
        Vec::new()
    } else {
        vec![ParamIssue::new("name", "Invalid")]
    }
}

async fn head_oid_of(ctx: &CommandContext) -> Result<Option<Oid>> {
    let h = ctx
        .engine
        .discovery
        .head(ctx.info(), &ctx.call_options())
        .await?;
    Ok(h.oid)
}

async fn write_files(
    ctx: &CommandContext,
    fs: &dyn FileSystemPort,
    edits: &BTreeMap<String, Option<String>>,
) -> Result<Vec<Pathspec>> {
    let Some(root) = ctx.info().worktree.clone() else {
        return Err(bad(ErrorCode::PreconditionFailed, "bare"));
    };
    let o = ctx.call_options();
    let mut specs = Vec::new();
    for (path, content) in edits {
        let rel = RepoRelativePath::parse(path)?;
        let abs = PathBuf::from(root.join(&rel).as_str());
        match content {
            None => {
                fs.remove(&abs, &RemoveOptions { recursive: false }, &o)
                    .await?;
            }
            Some(content) => {
                if let Some(dir) = abs.parent() {
                    fs.mkdirp(dir, &o).await?;
                }
                fs.write_file_atomic(&abs, content.as_bytes(), &o).await?;
            }
        }
        specs.push(Pathspec::new(path.clone()));
    }
    Ok(specs)
}

async fn ref_value(ctx: &CommandContext, r: &RefName) -> Result<Option<Oid>> {
    let listed = ctx
        .engine
        .refs
        .list(
            ctx.info(),
            &RefListOptions {
                patterns: vec![r.as_str().to_owned()],
            },
            &ctx.call_options(),
        )
        .await?;
    Ok(listed.into_iter().find(|x| x.name == *r).map(|x| x.oid))
}

fn no_warnings<'a>() -> BoxFuture<'a, Result<Vec<Warning>>> {
    Box::pin(std::future::ready(Ok(Vec::new())))
}

/// Parameters of the sample `commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitParams {
    /// The message (non-empty).
    pub message: String,
    /// Files to write (`None` deletes) and stage first.
    #[serde(default)]
    pub files: BTreeMap<String, Option<String>>,
}

/// `commit`: writes `files`, stages them and commits the index on HEAD.
pub struct CommitHandler {
    fs: Arc<dyn FileSystemPort>,
}

impl CommandHandler for CommitHandler {
    type Params = CommitParams;
    type Output = Oid;

    fn command_type(&self) -> &'static str {
        "commit"
    }
    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }
    fn undoable(&self) -> bool {
        true
    }
    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }
    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Only(vec![OperationKind::Merge])
    }
    fn validate(&self, p: &CommitParams) -> Vec<ParamIssue> {
        if p.message.is_empty() {
            vec![ParamIssue::new("message", "Too small")]
        } else {
            Vec::new()
        }
    }
    fn describe(&self, _p: &CommitParams) -> Message {
        Message::new("sample.commit", "Commit")
    }
    fn touches(&self, _p: &CommitParams) -> Vec<ChangeArea> {
        vec![
            ChangeArea::Head,
            ChangeArea::Refs,
            ChangeArea::Index,
            ChangeArea::Worktree,
        ]
    }
    fn refs_touched(&self, _p: &CommitParams) -> RefsTouched {
        RefsTouched::Head
    }
    fn discards_worktree(&self, _p: &CommitParams) -> Option<Vec<Pathspec>> {
        None
    }
    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a CommitParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        no_warnings()
    }
    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a CommitParams,
    ) -> BoxFuture<'a, Result<Oid>> {
        Box::pin(async move {
            let repo = ctx.info();
            let o = ctx.call_options();
            let specs = write_files(ctx, &*self.fs, &p.files).await?;
            if !specs.is_empty() {
                ctx.engine
                    .working_tree
                    .stage(repo, &PathSelection::Paths(specs), &o)
                    .await?;
            }
            let tree = ctx
                .engine
                .ref_update
                .write_tree(repo, &WriteTreeOptions::default(), &o)
                .await?;
            let parent = head_oid_of(ctx).await?;
            let parents: Vec<Oid> = parent.iter().cloned().collect();
            let commit = ctx
                .engine
                .ref_update
                .commit_tree(repo, &tree, &parents, &format!("{}\n", p.message), &o)
                .await?;
            let expected = parent.map_or(ExpectedOld::MustNotExist, ExpectedOld::Oid);
            ctx.engine
                .ref_update
                .update(
                    repo,
                    &UpdatableRef::Head,
                    &commit,
                    &expected,
                    "sample: commit",
                    &o,
                )
                .await?;
            Ok(commit)
        })
    }
}

/// Parameters of the sample `stage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageParams {
    /// Files to write (`None` deletes) and stage.
    pub files: BTreeMap<String, Option<String>>,
}

/// `stage`: writes `files` and stages them.
pub struct StageHandler {
    fs: Arc<dyn FileSystemPort>,
}

impl CommandHandler for StageHandler {
    type Params = StageParams;
    type Output = ();

    fn command_type(&self) -> &'static str {
        "stage"
    }
    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }
    fn undoable(&self) -> bool {
        true
    }
    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }
    fn describe(&self, _p: &StageParams) -> Message {
        Message::new("sample.stage", "Stage")
    }
    fn touches(&self, _p: &StageParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Index, ChangeArea::Worktree]
    }
    fn refs_touched(&self, _p: &StageParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }
    fn discards_worktree(&self, _p: &StageParams) -> Option<Vec<Pathspec>> {
        None
    }
    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a StageParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        no_warnings()
    }
    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StageParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let specs = write_files(ctx, &*self.fs, &p.files).await?;
            if specs.is_empty() {
                return Ok(());
            }
            ctx.engine
                .working_tree
                .stage(
                    ctx.info(),
                    &PathSelection::Paths(specs),
                    &ctx.call_options(),
                )
                .await
        })
    }
}

/// Parameters of the sample ref handlers (`^[a-z][a-z0-9/-]*$`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameParams {
    /// The short name.
    pub name: String,
}

/// `branch.create` / `tag.create`: a ref at HEAD; `branch.delete` / `tag.delete`.
pub struct RefHandler {
    command_type: &'static str,
    prefix: &'static str,
    create: bool,
}

impl RefHandler {
    fn ref_of(&self, p: &NameParams) -> Result<RefName> {
        RefName::parse(&format!("{}{}", self.prefix, p.name))
    }
}

impl CommandHandler for RefHandler {
    type Params = NameParams;
    type Output = ();

    fn command_type(&self) -> &str {
        self.command_type
    }
    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }
    fn undoable(&self) -> bool {
        true
    }
    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }
    fn validate(&self, p: &NameParams) -> Vec<ParamIssue> {
        name_issues(&p.name)
    }
    fn describe(&self, p: &NameParams) -> Message {
        let key = match self.command_type {
            "branch.create" => "sample.branch.create",
            "branch.delete" => "sample.branch.delete",
            "tag.create" => "sample.tag.create",
            _ => "sample.tag.delete",
        };
        Message::new(key, format!("{} {}", self.command_type, p.name))
    }
    fn touches(&self, _p: &NameParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }
    fn refs_touched(&self, p: &NameParams) -> RefsTouched {
        RefsTouched::Names(self.ref_of(p).into_iter().collect())
    }
    fn discards_worktree(&self, _p: &NameParams) -> Option<Vec<Pathspec>> {
        None
    }
    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a NameParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let r = self.ref_of(p)?;
            let current = ref_value(ctx, &r).await?;
            if self.create && current.is_some() {
                return Err(bad(ErrorCode::PreconditionFailed, "exists"));
            }
            if !self.create && current.is_none() {
                return Err(bad(ErrorCode::NotFound, "missing"));
            }
            if !self.create {
                let h = ctx
                    .engine
                    .discovery
                    .head(ctx.info(), &ctx.call_options())
                    .await?;
                if h.ref_name.as_ref() == Some(&r) {
                    return Err(bad(ErrorCode::PreconditionFailed, "checked out"));
                }
            }
            Ok(Vec::new())
        })
    }
    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a NameParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let r = self.ref_of(p)?;
            let repo = ctx.info();
            let o = ctx.call_options();
            if self.create {
                let Some(at) = head_oid_of(ctx).await? else {
                    return Err(bad(ErrorCode::PreconditionFailed, "unborn"));
                };
                return ctx
                    .engine
                    .ref_update
                    .update(
                        repo,
                        &UpdatableRef::Ref(r),
                        &at,
                        &ExpectedOld::MustNotExist,
                        &format!("sample: {}", self.command_type),
                        &o,
                    )
                    .await;
            }
            let current = ref_value(ctx, &r).await?;
            ctx.engine
                .ref_update
                .delete(repo, &r, current.as_ref(), &o)
                .await
        })
    }
}

/// Parameters of the sample `tag.move`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagMoveParams {
    /// The tag's short name.
    pub name: String,
    /// The target commit (default HEAD).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

/// `tag.move`: points a tag at HEAD, snapshotting every ref (`RefsTouched::All`).
pub struct TagMoveHandler;

impl CommandHandler for TagMoveHandler {
    type Params = TagMoveParams;
    type Output = ();

    fn command_type(&self) -> &'static str {
        "tag.move"
    }
    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }
    fn undoable(&self) -> bool {
        true
    }
    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }
    fn validate(&self, p: &TagMoveParams) -> Vec<ParamIssue> {
        name_issues(&p.name)
    }
    fn describe(&self, _p: &TagMoveParams) -> Message {
        Message::new("sample.tagMove", "Move tag")
    }
    fn touches(&self, _p: &TagMoveParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }
    fn refs_touched(&self, _p: &TagMoveParams) -> RefsTouched {
        RefsTouched::All
    }
    fn discards_worktree(&self, _p: &TagMoveParams) -> Option<Vec<Pathspec>> {
        None
    }
    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a TagMoveParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        no_warnings()
    }
    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a TagMoveParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let r = RefName::parse(&format!("refs/tags/{}", p.name))?;
            let target = match &p.to {
                None => head_oid_of(ctx).await?,
                Some(to) => Some(Oid::parse(to)?),
            };
            let Some(target) = target else {
                return Err(bad(ErrorCode::PreconditionFailed, "unborn"));
            };
            ctx.engine
                .ref_update
                .update(
                    ctx.info(),
                    &UpdatableRef::Ref(r),
                    &target,
                    &ExpectedOld::Unconditional,
                    "sample: move",
                    &ctx.call_options(),
                )
                .await
        })
    }
}

/// Parameters of the sample `reset`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetParams {
    /// `soft`, `mixed` or `hard`.
    pub mode: ResetMode,
    /// First parents to go back.
    pub steps: u32,
}

/// `reset`: moves HEAD's branch `steps` first parents back (`soft`, `mixed` or `hard`).
pub struct ResetHandler;

impl CommandHandler for ResetHandler {
    type Params = ResetParams;
    type Output = ();

    fn command_type(&self) -> &'static str {
        "reset"
    }
    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }
    fn undoable(&self) -> bool {
        true
    }
    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }
    fn validate(&self, p: &ResetParams) -> Vec<ParamIssue> {
        if p.mode == ResetMode::Keep {
            vec![ParamIssue::new("mode", "Invalid enum value")]
        } else {
            Vec::new()
        }
    }
    fn describe(&self, _p: &ResetParams) -> Message {
        Message::new("sample.reset", "Reset")
    }
    fn touches(&self, p: &ResetParams) -> Vec<ChangeArea> {
        if p.mode == ResetMode::Hard {
            vec![
                ChangeArea::Head,
                ChangeArea::Refs,
                ChangeArea::Index,
                ChangeArea::Worktree,
            ]
        } else {
            vec![ChangeArea::Head, ChangeArea::Refs, ChangeArea::Index]
        }
    }
    fn refs_touched(&self, _p: &ResetParams) -> RefsTouched {
        RefsTouched::Head
    }
    fn discards_worktree(&self, p: &ResetParams) -> Option<Vec<Pathspec>> {
        (p.mode == ResetMode::Hard).then(|| vec![Pathspec::new(".")])
    }
    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a ResetParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        no_warnings()
    }
    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a ResetParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let repo = ctx.info();
            let o = ctx.call_options();
            let mut at = head_oid_of(ctx).await?;
            for _ in 0..p.steps {
                let Some(oid) = at else { break };
                let c = ctx.engine.log.commit(repo, &oid, &o).await?;
                at = c.parents.first().cloned();
            }
            let Some(at) = at else {
                return Err(bad(ErrorCode::PreconditionFailed, "not enough history"));
            };
            ctx.engine
                .reset
                .reset(
                    repo,
                    &ResetOptions {
                        target: Revspec::from(at),
                        mode: p.mode,
                        paths: Vec::new(),
                    },
                    &o,
                )
                .await
        })
    }
}

/// Parameters of the sample `discard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscardParams {
    /// Paths (non-empty list of non-empty paths).
    pub paths: Vec<String>,
    /// Also remove ignored files.
    #[serde(default)]
    pub ignored: bool,
}

/// `discard`: drops worktree changes of `paths` (tracked: from the index; untracked: deleted).
pub struct DiscardHandler {
    fs: Arc<dyn FileSystemPort>,
}

impl CommandHandler for DiscardHandler {
    type Params = DiscardParams;
    type Output = ();

    fn command_type(&self) -> &'static str {
        "discard"
    }
    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }
    fn undoable(&self) -> bool {
        true
    }
    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }
    fn validate(&self, p: &DiscardParams) -> Vec<ParamIssue> {
        if p.paths.is_empty() || p.paths.iter().any(String::is_empty) {
            vec![ParamIssue::new("paths", "Too small")]
        } else {
            Vec::new()
        }
    }
    fn describe(&self, _p: &DiscardParams) -> Message {
        Message::new("sample.discard", "Discard")
    }
    fn touches(&self, _p: &DiscardParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Worktree]
    }
    fn refs_touched(&self, _p: &DiscardParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }
    fn discards_worktree(&self, p: &DiscardParams) -> Option<Vec<Pathspec>> {
        Some(p.paths.iter().map(Pathspec::new).collect())
    }
    fn discards_ignored(&self, p: &DiscardParams) -> bool {
        p.ignored
    }
    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a DiscardParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        no_warnings()
    }
    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a DiscardParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let repo = ctx.info();
            let Some(root) = repo.worktree.clone() else {
                return Err(bad(ErrorCode::PreconditionFailed, "bare"));
            };
            let o = ctx.call_options();
            let specs: Vec<Pathspec> = p.paths.iter().map(Pathspec::new).collect();
            let st = ctx
                .engine
                .status
                .status(
                    repo,
                    &StatusOptions {
                        untracked: gitaverse_domain::UntrackedMode::All,
                        ignored: p.ignored,
                        paths: specs,
                    },
                    &o,
                )
                .await?;
            let mut tracked = Vec::new();
            for e in st.entries {
                if matches!(e.index, StatusCode::Untracked | StatusCode::Ignored) {
                    self.fs
                        .remove(
                            &PathBuf::from(root.join(&e.path).as_str()),
                            &RemoveOptions { recursive: false },
                            &o,
                        )
                        .await?;
                } else if e.worktree != StatusCode::Unmodified {
                    tracked.push(Pathspec::new(e.path.as_str()));
                }
            }
            if tracked.is_empty() {
                return Ok(());
            }
            ctx.engine
                .working_tree
                .discard(
                    repo,
                    &tracked,
                    &PathSides {
                        staged: false,
                        worktree: true,
                    },
                    &o,
                )
                .await
        })
    }
}

/// `commit` over `fs` (TS `commitHandler`).
pub fn commit_handler(fs: Arc<dyn FileSystemPort>) -> Arc<dyn AnyCommandHandler> {
    Arc::new(CommitHandler { fs })
}

/// `stage` over `fs` (TS `stageHandler`).
pub fn stage_handler(fs: Arc<dyn FileSystemPort>) -> Arc<dyn AnyCommandHandler> {
    Arc::new(StageHandler { fs })
}

/// `branch.create`, `branch.delete`, `tag.create`, `tag.delete` (TS `refHandlers`).
pub fn ref_handlers() -> Vec<Arc<dyn AnyCommandHandler>> {
    [
        ("branch.create", "refs/heads/", true),
        ("branch.delete", "refs/heads/", false),
        ("tag.create", "refs/tags/", true),
        ("tag.delete", "refs/tags/", false),
    ]
    .into_iter()
    .map(|(command_type, prefix, create)| {
        Arc::new(RefHandler {
            command_type,
            prefix,
            create,
        }) as Arc<dyn AnyCommandHandler>
    })
    .collect()
}

/// `tag.move` (TS `tagMoveHandler`).
pub fn tag_move_handler() -> Arc<dyn AnyCommandHandler> {
    Arc::new(TagMoveHandler)
}

/// `reset` (TS `resetHandler`).
pub fn reset_handler() -> Arc<dyn AnyCommandHandler> {
    Arc::new(ResetHandler)
}

/// `discard` over `fs` (TS `discardHandler`).
pub fn discard_handler(fs: Arc<dyn FileSystemPort>) -> Arc<dyn AnyCommandHandler> {
    Arc::new(DiscardHandler { fs })
}

/// Every sample handler (TS `sampleHandlers`).
pub fn sample_handlers(fs: &Arc<dyn FileSystemPort>) -> Vec<Arc<dyn AnyCommandHandler>> {
    let mut out = vec![
        commit_handler(Arc::clone(fs)),
        stage_handler(Arc::clone(fs)),
    ];
    out.extend(ref_handlers());
    out.push(tag_move_handler());
    out.push(reset_handler());
    out.push(discard_handler(Arc::clone(fs)));
    out
}

// --- harness -------------------------------------------------------------------------------------

/// The engine factory of the harness: discovery and engine of one fake.
struct FakeFactory {
    fake: FakeGit,
}

impl EngineFactory for FakeFactory {
    fn discover<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        ready(Ok(self.fake.info().clone()))
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        ready(Ok(self.fake.engine()))
    }
}

/// A fake session: a registry over one [`FakeGit`] and the session it opened.
pub struct FakeSession {
    /// The repository registry.
    pub registry: Arc<RepositoryRegistry>,
    /// The session.
    pub session: Arc<RepositorySession>,
}

impl fmt::Debug for FakeSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FakeSession").finish_non_exhaustive()
    }
}

/// Opens a session over `fake` with `clock` and `metrics` (no file watching events, no idle
/// index refresh).
pub async fn open_fake_session(
    fake: &FakeGit,
    clock: &FakeClock,
    metrics: Arc<dyn Metrics>,
) -> FakeSession {
    open_fake_session_with(fake, clock, metrics, false).await
}

/// [`open_fake_session`], with the refresh scheduler's status prefetch on when
/// `prefetch_status` is true (a status-relevant refresh then reloads status on the registry's
/// background tasks, where a failing reload emits `refresh.failed`).
pub async fn open_fake_session_with(
    fake: &FakeGit,
    clock: &FakeClock,
    metrics: Arc<dyn Metrics>,
    prefetch_status: bool,
) -> FakeSession {
    let governor = Arc::new(ResourceGovernor::new(
        ResourceGovernorOptions {
            total_bytes: 64 * 1024 * 1024,
            max_cat_file_processes: 4,
            background_after: Duration::from_secs(600),
        },
        Arc::new(clock.clone()),
    ));
    let registry = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: Arc::new(FakeFactory { fake: fake.clone() }),
        watcher: Arc::new(FakeFileWatcher::new()) as Arc<dyn FileWatcherPort>,
        fs: Arc::clone(fake.fs()) as Arc<dyn FileSystemPort>,
        clock: Arc::new(clock.clone()),
        metrics,
        governor,
        refresh: RefreshSchedulerOptions {
            idle_refresh_index: Some(Duration::ZERO),
            prefetch_status: Some(prefetch_status),
            ..RefreshSchedulerOptions::default()
        },
    }));
    let path = fake
        .info()
        .worktree
        .as_ref()
        .unwrap_or(&fake.info().git_dir)
        .as_str()
        .to_owned();
    let session = registry
        .open(
            Path::new(&path),
            OpenOptions::default(),
            &CallOptions::default(),
        )
        .await
        .expect("open the fake session");
    FakeSession { registry, session }
}

/// Options of [`make_harness`] (TS `HarnessOptions`).
pub struct HarnessOptions {
    /// Handlers registered after the samples.
    pub handlers: Vec<Arc<dyn AnyCommandHandler>>,
    /// Register the sample handlers (default true).
    pub samples: bool,
    /// The journal's store (default a new one).
    pub store: Option<Arc<InMemoryDocumentStore>>,
    /// A store port to use for the journal instead of `store` (a wrapper around it).
    pub journal_store: Option<Arc<dyn DocumentStorePort>>,
    /// Backup size cap.
    pub max_backup_bytes: Option<u64>,
    /// The repository (default a new [`FakeGit`]).
    pub fake: Option<FakeGit>,
    /// Give the snapshot store a backup strategy (default true).
    pub backup: bool,
    /// Reload status after status-relevant refreshes (default false; see
    /// [`open_fake_session_with`]). The reload runs on `sessions.tasks()`.
    pub prefetch_status: bool,
}

impl Default for HarnessOptions {
    fn default() -> Self {
        Self {
            handlers: Vec::new(),
            samples: true,
            store: None,
            journal_store: None,
            max_backup_bytes: None,
            fake: None,
            backup: true,
            prefetch_status: false,
        }
    }
}

impl fmt::Debug for HarnessOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HarnessOptions")
            .field("samples", &self.samples)
            .finish_non_exhaustive()
    }
}

/// Unit-test harness (TS `Harness`): a real session over a [`FakeGit`], with the full pipeline
/// (registry, executor, snapshots, backup, journal) wired.
pub struct Harness {
    /// The repository.
    pub fake: FakeGit,
    /// The session registry.
    pub sessions: Arc<RepositoryRegistry>,
    /// The session.
    pub session: Arc<RepositorySession>,
    /// The command registry.
    pub registry: Arc<CommandRegistry>,
    /// The executor.
    pub executor: Arc<CommandExecutor>,
    /// The journal.
    pub journal: Arc<UndoJournal>,
    /// The snapshot store.
    pub snapshots: Arc<SnapshotStore>,
    /// The backup strategy.
    pub backup: Arc<UndoBackupStrategy>,
    /// The journal's store.
    pub store: Arc<InMemoryDocumentStore>,
    /// The clock.
    pub clock: FakeClock,
    /// The metrics (TS `session.metrics`).
    pub metrics: Arc<FakeMetrics>,
    /// The logs (TS `session.logger`), installed as the thread's default subscriber.
    pub logs: RecordingLogger,
    /// Every executor event in order.
    pub events: Arc<Mutex<Vec<OpEvent>>>,
    /// Every session event in order (TS `session.recorded.events`).
    pub repo_events: Arc<Mutex<Vec<RepoEvent>>>,
    /// Output chunks of [`context`](Self::context) contexts.
    pub outputs: Arc<Mutex<Vec<OutputChunk>>>,
    /// Progress of [`context`](Self::context) contexts.
    pub progressed: Arc<Mutex<Vec<Progress>>>,
    _subscriptions: Vec<Release>,
    _log_guard: DefaultGuard,
}

impl fmt::Debug for Harness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Harness")
            .field("fake", &self.fake)
            .finish_non_exhaustive()
    }
}

/// Builds a [`Harness`].
pub async fn make_harness(opts: HarnessOptions) -> Harness {
    let logs = RecordingLogger::new();
    let log_guard = logs.install();
    let fake = opts.fake.unwrap_or_default();
    let clock = FakeClock::new();
    let store = opts
        .store
        .unwrap_or_else(|| Arc::new(InMemoryDocumentStore::new()));
    let metrics = Arc::new(FakeMetrics::new());
    let opened = open_fake_session_with(
        &fake,
        &clock,
        Arc::clone(&metrics) as Arc<dyn Metrics>,
        opts.prefetch_status,
    )
    .await;
    let fs: Arc<dyn FileSystemPort> = Arc::clone(fake.fs()) as Arc<dyn FileSystemPort>;
    let registry = Arc::new(CommandRegistry::new());
    let mut handlers = Vec::new();
    if opts.samples {
        handlers.extend(sample_handlers(&fs));
    }
    handlers.extend(opts.handlers);
    for h in handlers {
        registry.register(h).expect("register a handler").detach();
    }
    let backup = Arc::new(UndoBackupStrategy::new(Arc::clone(&fs)));
    let snapshots = Arc::new(SnapshotStore::new(
        Arc::new(clock.clone()),
        SnapshotStoreOptions {
            backup: opts.backup.then(|| Arc::clone(&backup)),
            max_backup_bytes: opts.max_backup_bytes,
            max_walk: None,
        },
    ));
    let journal_store = opts
        .journal_store
        .unwrap_or_else(|| Arc::clone(&store) as Arc<dyn DocumentStorePort>);
    let journal = Arc::new(UndoJournal::new(
        journal_store,
        Arc::new(clock.clone()),
        Arc::clone(&fs),
    ));
    let executor = Arc::new(CommandExecutor::new(CommandExecutorDeps {
        registry: Arc::clone(&registry),
        journal: Arc::clone(&journal),
        snapshots: Arc::clone(&snapshots),
        clock: Arc::new(clock.clone()),
        metrics: Arc::clone(&metrics) as Arc<dyn Metrics>,
        fs,
    }));
    let events: Arc<Mutex<Vec<OpEvent>>> = Arc::default();
    let recorded = Arc::clone(&events);
    let op_events = executor.events.on(move |e| lock(&recorded).push(e.clone()));
    let repo_events: Arc<Mutex<Vec<RepoEvent>>> = Arc::default();
    let recorded = Arc::clone(&repo_events);
    let session_events = opened
        .session
        .events
        .on(move |e| lock(&recorded).push(e.clone()));
    Harness {
        fake,
        sessions: opened.registry,
        session: opened.session,
        registry,
        executor,
        journal,
        snapshots,
        backup,
        store,
        clock,
        metrics,
        logs,
        events,
        repo_events,
        outputs: Arc::default(),
        progressed: Arc::default(),
        _subscriptions: vec![op_events, session_events],
        _log_guard: log_guard,
    }
}

impl Harness {
    /// Runs a command through the pipeline (TS `runner.run`).
    ///
    /// # Errors
    ///
    /// The executor's error.
    pub async fn run(&self, command_type: &str, params: Value) -> Result<CommandResult> {
        self.run_with(command_type, params, &RunOptions::default())
            .await
    }

    /// [`run`](Self::run) with options.
    ///
    /// # Errors
    ///
    /// The executor's error.
    pub async fn run_with(
        &self,
        command_type: &str,
        params: Value,
        opts: &RunOptions,
    ) -> Result<CommandResult> {
        self.executor
            .run(&self.session, &CommandSpec::new(command_type, params), opts)
            .await
    }

    /// Undoes the newest entry (TS `runner.undo`).
    ///
    /// # Errors
    ///
    /// The journal's error.
    pub async fn undo(&self) -> Result<CommandResult<JournalEntry>> {
        self.journal
            .undo(&self.session, &*self.executor, &CallOptions::default())
            .await
    }

    /// Redoes the oldest undone entry (TS `runner.redo`).
    ///
    /// # Errors
    ///
    /// The journal's error.
    pub async fn redo(&self) -> Result<CommandResult<JournalEntry>> {
        self.journal
            .redo(&self.session, &*self.executor, &CallOptions::default())
            .await
    }

    /// A context for calling stores directly (as a handler would see it); its output and
    /// progress go to [`outputs`](Self::outputs) and [`progressed`](Self::progressed).
    pub fn context(&self) -> CommandContext {
        self.context_with(CancellationToken::new())
    }

    /// [`context`](Self::context) with `cancel` as its token.
    pub fn context_with(&self, cancel: CancellationToken) -> CommandContext {
        let outputs = Arc::clone(&self.outputs);
        let progressed = Arc::clone(&self.progressed);
        CommandContext::new(
            Arc::clone(&self.session),
            command_engine(&self.session.engine),
            cancel,
            move |c: &OutputChunk| lock(&outputs).push(c.clone()),
            move |p: &Progress| lock(&progressed).push(p.clone()),
        )
    }

    /// The executor events so far.
    pub fn events(&self) -> Vec<OpEvent> {
        lock(&self.events).clone()
    }

    /// The names of the executor events so far.
    pub fn event_names(&self) -> Vec<&'static str> {
        lock(&self.events).iter().map(OpEvent::name).collect()
    }

    /// The session events so far.
    pub fn repo_events(&self) -> Vec<RepoEvent> {
        lock(&self.repo_events).clone()
    }

    /// The observable state without our own undo chain ref.
    pub fn state(&self) -> ObservableState {
        let mut s = self.fake.observable();
        s.refs.remove(gitaverse_app_commands::UNDO_REF_NAME);
        s
    }

    /// Closes the session.
    pub async fn dispose(&self) {
        self.sessions.dispose().await;
    }
}

/// A file-backed `DocumentStorePort` for integration tests (TS `FileDocumentStore`): the
/// production JSON document store of `gitaverse-adapter-os` over `dir`, with durable appends. A
/// new instance over the same directory is how the tests simulate a process restart.
pub fn file_document_store(dir: &Path) -> Arc<dyn DocumentStorePort> {
    Arc::new(
        gitaverse_adapter_os::JsonFileDocumentStore::with_os_file_system(
            dir,
            Arc::new(gitaverse_adapter_os::OsFileSystem::new()),
            None,
        ),
    )
}

// --- real repositories (the stack of `commands.int.test.ts`) ------------------------------------

/// A write engine pool registry with nothing to dispose: the read engine owns its `cat-file`
/// pools and disposes them with the session.
struct NoPools;

impl gitaverse_git_engine::PoolRegistry for NoPools {
    fn dispose_for<'a>(&'a self, _repo: &'a RepositoryInfo) -> BoxFuture<'a, Result<()>> {
        ready(Ok(()))
    }
}

/// The real git CLI engine (read and write ports) for `repo`: git located once, the fixture
/// environment (temporary `HOME`, pinned config) for every command, the real OS ports of
/// `gitaverse_git_fixtures::real_os`. Predates the root `real_git_engine_factory` of this
/// crate (TS `realGitEngineFactory`), which the module tests may move onto; the same construction as the
/// `queries` module's real session.
pub async fn real_git_engine(repo: &gitaverse_git_fixtures::Repo) -> GitEngine {
    use gitaverse_git_exec::{
        CatFileBatchPool, CatFileBatchPoolOptions, ClassMax, EnvPolicy, GitExecutor,
        GitExecutorDeps, GitInstallation, GitLocator, GitLocatorDeps, GitRunner, ProcessScheduler,
        ProcessSchedulerOptions, StderrClassifier,
    };
    use gitaverse_git_fixtures::real_os::{RealClock, RealEnv, RealFileSystem, RealProcessSpawner};
    use gitaverse_kernel::TimerSource;
    let clock = RealClock::new();
    let spawner: Arc<dyn gitaverse_ports::ProcessSpawnerPort> =
        Arc::new(RealProcessSpawner::with_clock(&clock));
    let clock: Arc<dyn gitaverse_ports::ClockPort> = Arc::new(clock);
    let fs: Arc<dyn FileSystemPort> = Arc::new(RealFileSystem);
    let env: Arc<dyn gitaverse_ports::EnvPort> = Arc::new(RealEnv::new(repo.env().clone()));
    let program = PathBuf::from(repo.git_executable());
    let preferred = program
        .is_absolute()
        .then(|| program.to_string_lossy().into_owned());
    let locator = GitLocator::new(GitLocatorDeps {
        env,
        fs: Arc::clone(&fs),
        spawner: Arc::clone(&spawner),
        env_policy: EnvPolicy::default(),
    });
    let located = locator
        .locate(preferred.as_deref(), &CallOptions::default())
        .await
        .unwrap_or_else(|e| panic!("real_git_engine: locate git: {}", e.message().fallback));
    let installation = GitInstallation {
        env: repo.env().clone(),
        ..located
    };
    let scheduler = ProcessScheduler::new(ProcessSchedulerOptions {
        max_concurrent: 6,
        reserved_interactive: 1,
        per_repo_max: 6,
        clock: Arc::clone(&clock) as Arc<dyn TimerSource>,
        metrics: Arc::new(gitaverse_kernel::NoopMetrics),
        aging: None,
        class_max: ClassMax::default(),
    })
    .expect("a process scheduler");
    let executor: Arc<dyn GitRunner> = Arc::new(GitExecutor::new(GitExecutorDeps {
        spawner,
        scheduler,
        clock: Arc::clone(&clock),
        metrics: Arc::new(gitaverse_kernel::NoopMetrics),
        classifier: Arc::new(StderrClassifier::new()),
        index_lock_retry_delay: Some(Duration::from_millis(20)),
        exit_grace: None,
    }));
    let pool_runner = Arc::clone(&executor);
    let pool_installation = installation.clone();
    let pool_clock = Arc::clone(&clock);
    let read = gitaverse_git_engine::create_git_cli_read_engine(
        gitaverse_git_engine::GitCliReadEngineDeps {
            installation: installation.clone(),
            executor: Arc::clone(&executor),
            pool: Arc::new(move |repo: &RepositoryInfo| {
                Arc::new(
                    CatFileBatchPool::new(
                        Arc::clone(&pool_runner),
                        repo,
                        CatFileBatchPoolOptions {
                            max: 2,
                            idle: Duration::from_secs(10),
                            inline_max_bytes: 1024 * 1024,
                            installation: pool_installation.clone(),
                            clock: Arc::clone(&pool_clock) as Arc<dyn TimerSource>,
                            max_body_bytes: None,
                        },
                    )
                    .expect("a cat-file pool"),
                ) as Arc<dyn gitaverse_git_engine::read::ObjectPool>
            }),
            fs: Arc::clone(&fs),
            clock: Arc::clone(&clock),
            capabilities_override: gitaverse_git_engine::read::CapabilitiesOverride::default(),
            graph_batch_size: None,
        },
    );
    let write = gitaverse_git_engine::create_git_cli_write_engine(
        gitaverse_git_engine::GitCliWriteEngineDeps {
            installation,
            executor,
            fs,
            clock,
            pools: Arc::new(NoPools),
        },
    );
    GitEngine::new(read.read_engine(), read.disposer()).with_write(write)
}

/// An engine factory that always answers with one engine for one repository.
struct FixedFactory {
    info: RepositoryInfo,
    engine: GitEngine,
}

impl EngineFactory for FixedFactory {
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

/// A session over a real fixture repository on the real git CLI engine ([`real_git_engine`]),
/// with a fake clock for the registry, lock and refresh and no file watching events. Stands in
/// for TS `createTestSession({ engineFactory: realGitEngineFactory(repo), repo })` (it predates
/// the root `create_test_session` of this crate).
pub async fn open_real_session(repo: &gitaverse_git_fixtures::Repo) -> FakeSession {
    let engine = real_git_engine(repo).await;
    let info = engine
        .discovery
        .discover(repo.path(), &CallOptions::default())
        .await
        .unwrap_or_else(|e| panic!("open_real_session: discover: {}", e.message().fallback));
    let clock = FakeClock::new();
    let governor = Arc::new(ResourceGovernor::new(
        ResourceGovernorOptions {
            total_bytes: 64 * 1024 * 1024,
            max_cat_file_processes: 4,
            background_after: Duration::from_secs(600),
        },
        Arc::new(clock.clone()),
    ));
    let registry = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: Arc::new(FixedFactory { info, engine }),
        watcher: Arc::new(FakeFileWatcher::new()) as Arc<dyn FileWatcherPort>,
        fs: Arc::new(gitaverse_git_fixtures::real_os::RealFileSystem),
        clock: Arc::new(clock),
        metrics: Arc::new(FakeMetrics::new()),
        governor,
        refresh: RefreshSchedulerOptions {
            idle_refresh_index: Some(Duration::ZERO),
            prefetch_status: Some(false),
            ..RefreshSchedulerOptions::default()
        },
    }));
    let session = registry
        .open(repo.path(), OpenOptions::default(), &CallOptions::default())
        .await
        .unwrap_or_else(|e| panic!("open_real_session: open: {}", e.message().fallback));
    FakeSession { registry, session }
}
