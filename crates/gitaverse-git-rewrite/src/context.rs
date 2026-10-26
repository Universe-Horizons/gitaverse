//! Shared plumbing of the rewrite engine (port of `rewrite/internal/context.ts`):
//! dependencies, command construction and execution with local stderr refinement, and the state
//! reading that turns a finished or stopped git command into an outcome (State machine: none →
//! in progress → stopped / completed).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use gitaverse_domain::{Oid, RepoRelativePath, RepositoryInfo, RepositoryOperationState, Revspec};
use gitaverse_git_exec::{GitCommandBuilder, GitInstallation, GitOutput, GitRunner, RunOptions};
use gitaverse_git_parsers::OperationStateReader;
use gitaverse_git_read::internal::PortFs;
use gitaverse_git_read::{ObjectPool, PoolFactory};
use gitaverse_git_write::internal::{
    PathApi, Refinement, aborted, oid_from_output, refine, stderr_of, text, without_signal,
};
use gitaverse_kernel::{
    AppError, CallOptions, DetailValue, ErrorCode, Message, MessageParam, Result,
};
use gitaverse_ports::{
    ClockPort, ConflictEntry, FileSystemPort, Pathspec, ProcessSpawnerPort, StopReason,
    StoppedOutcome,
};
use regex::Regex;

use crate::bridge::SequenceEditorBridge;
use crate::parse::parse_unmerged_entries;

/// Dependencies of [`create_git_cli_rewrite_engine`](crate::create_git_cli_rewrite_engine)
/// (TS `GitCliRewriteEngineDeps`; there is no logger: the engine logs through `tracing`).
#[derive(Clone)]
pub struct GitCliRewriteEngineDeps {
    /// The located git.
    pub installation: GitInstallation,
    /// A `GitExecutor`, or any decorated [`GitRunner`] around one.
    pub executor: Arc<dyn GitRunner>,
    /// State files, the bridge files, merge messages and merge-tool files.
    pub fs: Arc<dyn FileSystemPort>,
    /// The engine's clock.
    pub clock: Arc<dyn ClockPort>,
    /// Creates the object pool of a worktree (stage contents and merge-tool files). Called at
    /// most once per repository id and git directory; the engine disposes the pools it
    /// obtained.
    pub pool: PoolFactory,
    /// Starts external merge tools; without it `merge_tool.launch` returns `Unsupported`.
    pub spawner: Option<Arc<dyn ProcessSpawnerPort>>,
}

impl std::fmt::Debug for GitCliRewriteEngineDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitCliRewriteEngineDeps")
            .field("installation", &self.installation.executable)
            .field("spawner", &self.spawner.is_some())
            .finish_non_exhaustive()
    }
}

fn message(
    key: &'static str,
    fallback: &'static str,
    params: &[(&'static str, MessageParam)],
) -> Message {
    params
        .iter()
        .fold(Message::new(key, fallback), |m, (name, value)| {
            m.with_param(name, value.clone())
        })
}

/// `InvalidArgument` raised by the engine before git runs (`key` is the full message key,
/// `error.rewrite.<name>`).
pub(crate) fn invalid_argument(
    key: &'static str,
    fallback: &'static str,
    params: &[(&'static str, MessageParam)],
) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message(key, fallback, params))
}

/// An error of `code` raised by the engine itself.
pub(crate) fn engine_error(
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
    details: Vec<(&str, DetailValue)>,
    params: &[(&'static str, MessageParam)],
) -> AppError {
    details.into_iter().fold(
        AppError::new(code, message(key, fallback, params)),
        |e, (k, v)| e.with_detail(k, v),
    )
}

/// `PreconditionFailed`: a bare repository has no worktree.
pub(crate) fn bare_error() -> AppError {
    engine_error(
        ErrorCode::PreconditionFailed,
        "error.rewrite.bare",
        "A bare repository has no worktree.",
        Vec::new(),
        &[],
    )
}

/// Compiles a JavaScript pattern of the TS module (`None` only for a defect the tests catch).
pub(crate) fn pattern(source: &str, multiline: bool) -> Option<Regex> {
    let compiled = gitaverse_git_exec::js_regex(source, multiline);
    debug_assert!(compiled.is_ok(), "invalid pattern {source}");
    compiled.ok()
}

/// Whether `re` matches `text` (a pattern that failed to compile never matches).
pub(crate) fn matches(re: Option<&Regex>, text: &str) -> bool {
    re.is_some_and(|r| r.is_match(text))
}

/// Refinement shared by every command that may meet an unresolved index: git refuses to start
/// (nothing changed), which must not be read as "stopped with conflicts".
pub(crate) fn unmerged_refusal() -> Refinement {
    Refinement::new(
        "error.git.unmergedRefusal",
        r"you need to resolve your current index first|^error: (?:Merging|Cherry-picking|Reverting|Committing|Pulling) is not possible because you have unmerged files|^fatal: Exiting because of an unresolved conflict|^error: you have staged changes in your working tree",
        true,
        ErrorCode::Conflict,
        "Resolve the conflicted files first.",
    )
    .reason("unresolvedConflicts")
    .from_codes(&[ErrorCode::Conflict, ErrorCode::GitFailed])
}

/// Error codes that mean git refused before changing anything.
const REFUSAL_CODES: [ErrorCode; 4] = [
    ErrorCode::InvalidArgument,
    ErrorCode::OperationInProgress,
    ErrorCode::NotARepository,
    ErrorCode::GitVersionUnsupported,
];

/// `details.matcher` of an error (`""` when absent).
pub(crate) fn matcher_of(e: &AppError) -> &str {
    e.details()
        .get("matcher")
        .and_then(DetailValue::as_str)
        .unwrap_or("")
}

/// A command's settled state: finished, or stopped part-way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Settled {
    /// The command finished.
    Done {
        output: GitOutput,
        head: Option<Oid>,
    },
    /// The command stopped part-way.
    Stopped(StoppedOutcome),
}

fn in_progress(s: &RepositoryOperationState) -> bool {
    !matches!(
        s,
        RepositoryOperationState::None | RepositoryOperationState::Bisect
    )
}

/// The TS `kind` of an operation state.
pub(crate) fn operation_kind(s: &RepositoryOperationState) -> &'static str {
    match s {
        RepositoryOperationState::None => "none",
        RepositoryOperationState::Merge { .. } => "merge",
        RepositoryOperationState::Rebase { .. } => "rebase",
        RepositoryOperationState::CherryPick { .. } => "cherryPick",
        RepositoryOperationState::Revert { .. } => "revert",
        RepositoryOperationState::Bisect => "bisect",
    }
}

static EXEC_FAILED: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^warning: execution failed: ", true));
static HOOK_REFUSED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r"^Not committing merge; use 'git commit' to complete the merge\.",
        true,
    )
});
static NOW_EMPTY: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r"The previous (?:cherry-pick|commit) is now empty|^nothing to commit|--allow-empty",
        true,
    )
});

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The runtime shared by every port of the rewrite engine.
pub(crate) struct RewriteContext {
    deps: GitCliRewriteEngineDeps,
    bridge: SequenceEditorBridge,
    op_state: OperationStateReader<PortFs>,
    path: PathApi,
    pools: Mutex<HashMap<String, Arc<dyn ObjectPool>>>,
}

impl std::fmt::Debug for RewriteContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RewriteContext")
            .field("deps", &self.deps)
            .finish_non_exhaustive()
    }
}

impl RewriteContext {
    pub(crate) fn new(deps: GitCliRewriteEngineDeps) -> Self {
        let platform = deps.installation.platform;
        Self {
            bridge: SequenceEditorBridge::new(Arc::clone(&deps.fs), platform),
            op_state: OperationStateReader::new(PortFs(Arc::clone(&deps.fs))),
            path: PathApi::of(platform),
            pools: Mutex::new(HashMap::new()),
            deps,
        }
    }

    pub(crate) fn deps(&self) -> &GitCliRewriteEngineDeps {
        &self.deps
    }

    pub(crate) fn bridge(&self) -> &SequenceEditorBridge {
        &self.bridge
    }

    pub(crate) fn fs(&self) -> &dyn FileSystemPort {
        self.deps.fs.as_ref()
    }

    /// Native path functions of the installation's platform.
    pub(crate) fn path(&self) -> PathApi {
        self.path
    }

    /// The object pool of `repo` (created on first use, one per worktree).
    pub(crate) fn pool(&self, repo: &RepositoryInfo) -> Arc<dyn ObjectPool> {
        let key = format!("{}\0{}", repo.id, repo.git_dir);
        let mut pools = lock(&self.pools);
        Arc::clone(pools.entry(key).or_insert_with(|| (self.deps.pool)(repo)))
    }

    /// Disposes every pool obtained so far; never fails (a failure is logged).
    pub(crate) async fn dispose_pools(&self) {
        let all: Vec<Arc<dyn ObjectPool>> = lock(&self.pools).drain().map(|(_, p)| p).collect();
        for p in all {
            if let Err(e) = p.dispose().await {
                tracing::warn!(code = %e.code(), "rewriteEngine.pool.disposeFailed");
            }
        }
    }

    /// A command builder for `repo`.
    pub(crate) fn git(&self, repo: &RepositoryInfo) -> GitCommandBuilder {
        GitCommandBuilder::new(Some(repo), &self.deps.installation)
    }

    /// Runs a built command, refining a generic failure with `rules`.
    pub(crate) async fn run(
        &self,
        b: GitCommandBuilder,
        opts: &CallOptions,
        rules: &[Refinement],
    ) -> Result<GitOutput> {
        if let Some(stop) = aborted(opts) {
            return Err(stop);
        }
        let cmd = b.build();
        match self
            .deps
            .executor
            .run(&cmd, RunOptions::default(), opts)
            .await
        {
            Ok(out) => Ok(out),
            Err(e) if rules.is_empty() => Err(e),
            Err(e) => Err(refine(&e, rules)),
        }
    }

    /// The commit HEAD points at, or `None` when HEAD is unborn.
    pub(crate) async fn head_oid(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<Option<Oid>> {
        // A fixed, valid revision expression.
        let rev = Revspec::parse("HEAD^{commit}")?;
        let out = self
            .run(
                self.git(repo)
                    .sub("rev-parse")
                    .flag("-q")
                    .flag("--verify")
                    .rev(&rev)
                    .expect_exit(&[0, 1]),
                opts,
                &[],
            )
            .await?;
        if out.exit_code != 0 {
            return Ok(None);
        }
        oid_from_output(&out, "rev-parse").map(Some)
    }

    /// The operation in progress, from the state files of the worktree's git directory.
    pub(crate) async fn operation_state(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<RepositoryOperationState> {
        self.op_state.read(repo, opts).await
    }

    /// Unmerged paths (`git ls-files -u -z`), optionally limited to `paths`.
    pub(crate) async fn conflicts(
        &self,
        repo: &RepositoryInfo,
        paths: Option<&[RepoRelativePath]>,
        opts: &CallOptions,
    ) -> Result<Vec<ConflictEntry>> {
        let mut b = self
            .git(repo)
            .sub("ls-files")
            .flag("-u")
            .flag("-z")
            .read_only();
        if let Some(paths) = paths {
            let specs: Vec<Pathspec> = paths.iter().map(|p| Pathspec::new(p.as_str())).collect();
            b = b.pathspecs(&specs);
        }
        let out = self.run(b, opts, &[]).await?;
        parse_unmerged_entries(&out.stdout)
    }

    /// A file under the worktree's git directory.
    pub(crate) fn git_dir_file(&self, repo: &RepositoryInfo, parts: &[&str]) -> String {
        let mut all = vec![repo.git_dir.as_str()];
        all.extend_from_slice(parts);
        self.path.join(&all)
    }

    /// Turns a finished rewrite command into its settled state. `before` is the operation state
    /// before a command that starts an operation; it is `None` for continue/skip, which act on
    /// the operation in progress.
    ///
    /// - A refusal (`InvalidArgument`, `OperationInProgress`, unresolved index …) stays an
    ///   error.
    /// - Otherwise, when git left an operation in progress that was not there before, or
    ///   unmerged paths, the command stopped part-way: `Ok` with a [`StoppedOutcome`].
    /// - A failure that changed nothing stays an error; a success is `Done`.
    ///
    /// The state is read without the caller's cancellation: the command already ran, and its
    /// effect must be reported.
    pub(crate) async fn settle(
        &self,
        repo: &RepositoryInfo,
        result: Result<GitOutput>,
        before: Option<&RepositoryOperationState>,
        opts: &CallOptions,
    ) -> Result<Settled> {
        if let Err(e) = &result
            && (REFUSAL_CODES.contains(&e.code()) || matcher_of(e) == "unmergedRefusal")
        {
            return Err(e.clone());
        }
        let q = without_signal(opts);
        let after = match self.operation_state(repo, &q).await {
            Ok(after) => after,
            Err(e) => return Err(result.err().unwrap_or(e)),
        };
        let changed = before.is_none_or(|b| b != &after);
        let conflicts = match self.conflicts(repo, None, &q).await {
            Ok(c) => c,
            Err(e) => return Err(result.err().unwrap_or(e)),
        };
        let stopped =
            (in_progress(&after) && changed) || (result.is_err() && !conflicts.is_empty());
        if !stopped {
            let output = result?;
            let head = self.head_oid(repo, &q).await?;
            return Ok(Settled::Done { output, head });
        }
        let head = self.head_oid(repo, &q).await?;
        let reason = self.reason(repo, &result, &after, &conflicts, &q).await;
        Ok(Settled::Stopped(StoppedOutcome {
            reason,
            operation: after,
            conflicts,
            head,
        }))
    }

    async fn reason(
        &self,
        repo: &RepositoryInfo,
        result: &Result<GitOutput>,
        op: &RepositoryOperationState,
        conflicts: &[ConflictEntry],
        opts: &CallOptions,
    ) -> StopReason {
        if !conflicts.is_empty() {
            return StopReason::Conflicts;
        }
        let said = match result {
            Ok(out) => format!("{}\n{}", out.stderr, text(&out.stdout)),
            Err(e) => stderr_of(e).to_owned(),
        };
        if matches!(op, RepositoryOperationState::Rebase { .. }) {
            let amend = self.git_dir_file(repo, &["rebase-merge", "amend"]);
            if self.fs().exists(Path::new(&amend), opts).await {
                return StopReason::Edit;
            }
            if matches(EXEC_FAILED.as_ref(), &said) {
                return StopReason::Exec;
            }
            if result.is_ok() {
                return StopReason::Break;
            }
            if matches(NOW_EMPTY.as_ref(), &said) {
                return StopReason::Empty;
            }
            return StopReason::Other;
        }
        if let Err(e) = result {
            if matches(HOOK_REFUSED.as_ref(), &said) {
                return StopReason::Hook;
            }
            if e.code() == ErrorCode::NothingToCommit || matches(NOW_EMPTY.as_ref(), &said) {
                return StopReason::Empty;
            }
        }
        StopReason::Other
    }
}
