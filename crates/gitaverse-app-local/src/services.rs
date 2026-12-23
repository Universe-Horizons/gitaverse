//! Facade services of the 0.2 local commands (port of `local/services.ts`). Every mutation goes
//! through the `CommandExecutor` (lock, preconditions, snapshot, journal, refresh, events); the
//! services only convert their arguments (native paths, domain selections) into command
//! parameters. A few read helpers (lists, the commit template) read through the session's
//! engine directly.
//!
//! TS option bags (`opts: { force?: boolean }`) become `*Request` structs with `Default`; the
//! TS `RunOptions` argument is a `&RunOptions` (pass `&RunOptions::default()`).

use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::{CommandExecutor, CommandResult, CommandSpec, RunOptions};
use gitaverse_app_session::RepositorySession;
use gitaverse_domain::{
    ConfigScope, Identity, Oid, RepoPath, RepoRelativePath, StashRef, Submodule, Worktree,
};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Result};
use gitaverse_patch::HunkSelection;
use gitaverse_ports::{EnvPort, FileSystemPort, HookInfo};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::handlers::worktree::same_path;
use crate::paths::{to_repo_relative, to_repo_relative_list, to_repo_relative_vec};
use crate::support::local_fail;
use crate::trailers::{preview_trailers, strip_template_comments};
use crate::types::{
    AmendMessageParams, ApplyPatchParams, BranchCreateParams, BranchCreateResult,
    BranchDeleteParams, BranchDeleteResult, BranchRenameParams, BranchRenameResult, CheckoutParams,
    CheckoutPolicy, CheckoutResult, CleanParams, CommitParams, DiscardParams, DiscardTarget,
    HooksEnabledParams, HooksEnabledResult, HooksPathParams, HooksPathResult, HunkSelectionParams,
    IgnoreAddParams, IgnoreAddResult, IgnoreFile, LocalPathList, LocalResetMode, ResetParams,
    ResetResult, RestoreFromCommitParams, RevertHunkFromCommitParams, RevertParams, RevertResult,
    SelectedHunkParams, SetAside, SetUpstreamParams, SetUpstreamResult, StageHunksParams,
    StagePathsParams, StashApplyParams, StashApplyPathsParams, StashApplyResult, StashDropParams,
    StashDropResult, StashPushParams, StashPushResult, StashRenameParams, StashRenameResult,
    StopTrackingParams, SubmoduleAddParams, SubmoduleInitParams, SubmoduleInitResult,
    SubmoduleRemoveParams, SubmoduleResult, SubmoduleUpdateParams, TagCreateParams,
    TagDeleteParams, TagDeleteResult, TagMoveParams, TagMoveResult, TagRenameParams, TagResult,
    WorktreeAddParams, WorktreeAddResult, WorktreeChanges, WorktreeFacts, WorktreeLockParams,
    WorktreeLockResult, WorktreeLoss, WorktreePathParams, WorktreePruneParams,
    WorktreeRemoveParams, WorktreeRemoveResult,
};
use crate::worktree_loss::{WorktreeReader, held_branch, is_foreign};

/// What every local service needs (TS `LocalServiceDeps`).
#[derive(Clone)]
pub struct LocalServiceDeps {
    /// The executor every mutation runs through.
    pub executor: Arc<CommandExecutor>,
}

impl fmt::Debug for LocalServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalServiceDeps").finish_non_exhaustive()
    }
}

/// Options of the hunk/line operations: the context lines of the diff the selection is from
/// (TS `SelectionOptions`, which extends `RunOptions`).
#[derive(Debug, Clone, Default)]
pub struct SelectionOptions {
    /// The run options.
    pub run: RunOptions,
    /// Context lines of the diff the selection was made on (default 3).
    pub context: Option<u32>,
}

impl SelectionOptions {
    fn context(&self) -> u32 {
        self.context.unwrap_or(3)
    }
}

fn not_json(e: &serde_json::Error) -> AppError {
    AppError::internal(format!(
        "a local command result has an unexpected shape: {e}"
    ))
}

/// Runs `type` with `params` (Template method: every service mutation ends here; TS
/// `CommandFacade`).
#[derive(Clone)]
struct CommandFacade {
    executor: Arc<CommandExecutor>,
}

impl CommandFacade {
    fn new(deps: LocalServiceDeps) -> Self {
        Self {
            executor: deps.executor,
        }
    }

    async fn run<P: Serialize, R: DeserializeOwned>(
        &self,
        session: &Arc<RepositorySession>,
        command_type: &str,
        params: &P,
        o: &RunOptions,
    ) -> Result<CommandResult<R>> {
        let params = serde_json::to_value(params).map_err(|e| not_json(&e))?;
        let r = self
            .executor
            .run(session, &CommandSpec::new(command_type, params), o)
            .await?;
        // The value comes from the handler registered for `type` (`local_handlers`).
        let value = serde_json::from_value(r.value).map_err(|e| not_json(&e))?;
        Ok(CommandResult {
            op_id: r.op_id,
            value,
            warnings: r.warnings,
            journal_entry_id: r.journal_entry_id,
        })
    }
}

fn selection_params(sel: &HunkSelection) -> HunkSelectionParams {
    HunkSelectionParams {
        path: sel.path.as_str().to_owned(),
        hunks: sel
            .hunks
            .iter()
            .map(|h| SelectedHunkParams {
                index: h.index,
                lines: h.lines.clone(),
            })
            .collect(),
    }
}

fn worktree_of(session: &RepositorySession) -> Option<&RepoPath> {
    session.info.worktree.as_ref()
}

fn paths_or_dot(p: LocalPathList) -> Vec<String> {
    match p {
        LocalPathList::All => vec![".".to_owned()],
        LocalPathList::Paths(p) => p,
    }
}

/// What `StagingService::discard` drops (TS `readonly string[] | 'all' | HunkSelection`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscardInput {
    /// Paths (native or repository-relative) or everything.
    Paths(LocalPathList),
    /// A hunk/line selection of the unstaged diff.
    Selection(HunkSelection),
}

/// Flags of `StagingService::discard`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiscardRequest {
    /// Also delete untracked files under the paths.
    pub untracked: bool,
    /// With `untracked`: delete ignored files too.
    pub ignored: bool,
    /// Also drop staged changes.
    pub staged: bool,
}

/// Flags of `StagingService::apply_patch` (`None`: index true, worktree and reverse false).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ApplyPatchRequest {
    /// Apply to the index (default true).
    pub index: Option<bool>,
    /// Apply to the worktree (default false).
    pub worktree: Option<bool>,
    /// Apply in reverse (default false).
    pub reverse: Option<bool>,
}

/// Options of `StagingService::clean`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanRequest {
    /// Restrict to these paths (native or repository-relative).
    pub paths: Option<Vec<String>>,
    /// Remove untracked directories (default true).
    pub directories: Option<bool>,
    /// Remove ignored files too (default false).
    pub ignored: Option<bool>,
}

/// Staging, discarding and restoring (F-040, F-041, F-042, F-045, F-046).
#[derive(Clone)]
pub struct StagingService {
    facade: CommandFacade,
}

impl fmt::Debug for StagingService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StagingService").finish_non_exhaustive()
    }
}

impl StagingService {
    /// The service over `deps.executor`.
    pub fn new(deps: LocalServiceDeps) -> Self {
        Self {
            facade: CommandFacade::new(deps),
        }
    }

    /// Stages paths (native or repository-relative) or everything.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for paths outside the worktree (nothing runs); the command's errors.
    pub async fn stage(
        &self,
        session: &Arc<RepositorySession>,
        paths: &LocalPathList,
        o: &RunOptions,
    ) -> Result<CommandResult<()>> {
        let paths = to_repo_relative_list(worktree_of(session), paths)?;
        self.facade
            .run(session, "stage", &StagePathsParams { paths }, o)
            .await
    }

    /// Unstages paths or everything (also before the first commit).
    ///
    /// # Errors
    ///
    /// As [`stage`](Self::stage).
    pub async fn unstage(
        &self,
        session: &Arc<RepositorySession>,
        paths: &LocalPathList,
        o: &RunOptions,
    ) -> Result<CommandResult<()>> {
        let paths = to_repo_relative_list(worktree_of(session), paths)?;
        self.facade
            .run(session, "unstage", &StagePathsParams { paths }, o)
            .await
    }

    /// Stages selected hunks/lines of the unstaged diff of one file.
    ///
    /// # Errors
    ///
    /// The command's errors (`PreconditionFailed` when the selection is stale).
    pub async fn stage_hunks(
        &self,
        session: &Arc<RepositorySession>,
        sel: &HunkSelection,
        o: &SelectionOptions,
    ) -> Result<CommandResult<()>> {
        let p = StageHunksParams {
            selection: selection_params(sel),
            context: o.context(),
        };
        self.facade.run(session, "stageHunks", &p, &o.run).await
    }

    /// Unstages selected hunks/lines of the staged diff of one file.
    ///
    /// # Errors
    ///
    /// As [`stage_hunks`](Self::stage_hunks).
    pub async fn unstage_hunks(
        &self,
        session: &Arc<RepositorySession>,
        sel: &HunkSelection,
        o: &SelectionOptions,
    ) -> Result<CommandResult<()>> {
        let p = StageHunksParams {
            selection: selection_params(sel),
            context: o.context(),
        };
        self.facade.run(session, "unstageHunks", &p, &o.run).await
    }

    /// Applies a raw unified patch to the index and/or the worktree.
    ///
    /// # Errors
    ///
    /// The command's errors (`Conflict` when the patch does not apply).
    pub async fn apply_patch(
        &self,
        session: &Arc<RepositorySession>,
        patch: &str,
        opts: ApplyPatchRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<()>> {
        let p = ApplyPatchParams {
            patch: patch.to_owned(),
            index: opts.index.unwrap_or(true),
            worktree: opts.worktree.unwrap_or(false),
            reverse: opts.reverse.unwrap_or(false),
        };
        self.facade.run(session, "applyPatch", &p, o).await
    }

    /// Discards changes of paths (or everything), or a hunk/line selection of the unstaged diff.
    /// `untracked` also deletes untracked files under the paths, `ignored` ignored ones,
    /// `staged` drops staged changes too. Undoable: the files are backed up first.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for paths outside the worktree; the command's errors.
    pub async fn discard(
        &self,
        session: &Arc<RepositorySession>,
        target: &DiscardInput,
        opts: DiscardRequest,
        o: &SelectionOptions,
    ) -> Result<CommandResult<()>> {
        let target = match target {
            DiscardInput::Selection(sel) => DiscardTarget::Hunks {
                selection: selection_params(sel),
                context: o.context(),
            },
            DiscardInput::Paths(paths) => DiscardTarget::Paths {
                paths: to_repo_relative_list(worktree_of(session), paths)?,
            },
        };
        let p = DiscardParams {
            target,
            staged: opts.staged,
            untracked: opts.untracked,
            ignored: opts.ignored,
        };
        self.facade.run(session, "discard", &p, &o.run).await
    }

    /// Discards a hunk/line selection of the unstaged diff.
    ///
    /// # Errors
    ///
    /// As [`discard`](Self::discard).
    pub async fn discard_hunks(
        &self,
        session: &Arc<RepositorySession>,
        sel: &HunkSelection,
        o: &SelectionOptions,
    ) -> Result<CommandResult<()>> {
        self.discard(
            session,
            &DiscardInput::Selection(sel.clone()),
            DiscardRequest::default(),
            o,
        )
        .await
    }

    /// Deletes untracked (and with `ignored`, ignored) files; returns the deleted paths.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for paths outside the worktree; the command's errors.
    pub async fn clean(
        &self,
        session: &Arc<RepositorySession>,
        opts: &CleanRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<Vec<String>>> {
        let paths = opts
            .paths
            .as_deref()
            .map(|p| to_repo_relative_vec(worktree_of(session), p))
            .transpose()?;
        let p = CleanParams {
            paths,
            directories: opts.directories.unwrap_or(true),
            ignored: opts.ignored.unwrap_or(false),
        };
        self.facade.run(session, "clean", &p, o).await
    }

    /// Reverse-applies a hunk/line selection of commit `oid` to the worktree (and with
    /// `to_index`, the index).
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn revert_hunk_from_commit(
        &self,
        session: &Arc<RepositorySession>,
        oid: &Oid,
        sel: &HunkSelection,
        to_index: bool,
        o: &SelectionOptions,
    ) -> Result<CommandResult<()>> {
        let p = RevertHunkFromCommitParams {
            oid: oid.as_str().to_owned(),
            selection: selection_params(sel),
            context: o.context(),
            to_index,
        };
        self.facade
            .run(session, "revertHunkFromCommit", &p, &o.run)
            .await
    }

    /// Restores paths (index and worktree) as they were in commit `oid`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for paths outside the worktree; the command's errors.
    pub async fn restore_from_commit(
        &self,
        session: &Arc<RepositorySession>,
        oid: &Oid,
        paths: &LocalPathList,
        o: &RunOptions,
    ) -> Result<CommandResult<()>> {
        let paths = paths_or_dot(to_repo_relative_list(worktree_of(session), paths)?);
        let p = RestoreFromCommitParams {
            oid: oid.as_str().to_owned(),
            paths,
            staged: true,
        };
        self.facade.run(session, "restoreFromCommit", &p, o).await
    }
}

/// Options of [`CommitService::commit`] (TS `CommitRequest`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitRequest {
    /// The message.
    pub message: String,
    /// Amend HEAD.
    pub amend: Option<bool>,
    /// Skip the hooks.
    pub no_verify: Option<bool>,
    /// `true` signs, `false` never signs, absent follows `commit.gpgSign`.
    pub sign: Option<bool>,
    /// Added as `Co-authored-by:` trailers.
    pub co_authors: Vec<Identity>,
    /// Allow a commit without changes.
    pub allow_empty: Option<bool>,
}

/// Dependencies of [`CommitService`] (TS `CommitServiceDeps`).
#[derive(Clone)]
pub struct CommitServiceDeps {
    /// The executor.
    pub executor: Arc<CommandExecutor>,
    /// Reads the commit template; without it `template` reports `source: none`.
    pub fs: Option<Arc<dyn FileSystemPort>>,
    /// Expands `~/` in `commit.template`.
    pub env: Option<Arc<dyn EnvPort>>,
}

impl fmt::Debug for CommitServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommitServiceDeps")
            .field("fs", &self.fs.is_some())
            .field("env", &self.env.is_some())
            .finish_non_exhaustive()
    }
}

/// Where the commit template came from (TS `CommitTemplateSource`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommitTemplateSource {
    /// The repository's local (or worktree) config.
    Repo,
    /// The global or system config.
    Global,
    /// No template configured.
    None,
}

/// The commit template text and where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct CommitTemplateView {
    /// The template without comment lines.
    pub text: String,
    /// Its source.
    pub source: CommitTemplateSource,
}

/// Commits, amend, co-authors and templates (F-043, F-044, F-047, F-048, F-053).
#[derive(Clone)]
pub struct CommitService {
    facade: CommandFacade,
    fs: Option<Arc<dyn FileSystemPort>>,
    env: Option<Arc<dyn EnvPort>>,
}

impl fmt::Debug for CommitService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommitService").finish_non_exhaustive()
    }
}

fn is_windows_absolute(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')
}

impl CommitService {
    /// The service over `deps`.
    pub fn new(deps: CommitServiceDeps) -> Self {
        Self {
            facade: CommandFacade::new(LocalServiceDeps {
                executor: deps.executor,
            }),
            fs: deps.fs,
            env: deps.env,
        }
    }

    /// Commits the index (co-authors become trailers). Amending a published commit succeeds
    /// with a `commit.amendPublished` warning.
    ///
    /// # Errors
    ///
    /// `NothingToCommit`, `HookRejected` (hook output in `details.hookOutput`, also streamed as
    /// `op.output`), `AuthFailed` when signing fails.
    pub async fn commit(
        &self,
        session: &Arc<RepositorySession>,
        req: &CommitRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<Oid>> {
        let p = CommitParams {
            message: req.message.clone(),
            amend: req.amend.unwrap_or(false),
            no_verify: req.no_verify.unwrap_or(false),
            sign: req.sign,
            co_authors: req.co_authors.clone(),
            allow_empty: req.allow_empty.unwrap_or(false),
        };
        self.facade.run(session, "commit", &p, o).await
    }

    /// Rewords HEAD keeping its tree (staged changes stay staged).
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn amend_message(
        &self,
        session: &Arc<RepositorySession>,
        message: &str,
        o: &RunOptions,
    ) -> Result<CommandResult<Oid>> {
        let p = AmendMessageParams {
            message: message.to_owned(),
            no_verify: false,
        };
        self.facade.run(session, "commit.amendMessage", &p, o).await
    }

    /// The commit template (`commit.template`) without comment lines (`core.commentChar`).
    /// `source: None` and empty text when none is configured.
    ///
    /// # Errors
    ///
    /// `NotFound` when the configured file does not exist (or `~` cannot be expanded).
    pub async fn template(
        &self,
        session: &RepositorySession,
        o: &CallOptions,
    ) -> Result<CommitTemplateView> {
        let listed = session.engine.config.list(Some(&session.info), o).await?;
        let mut entry: Option<(String, ConfigScope)> = None;
        let mut comment_char = "#".to_owned();
        for e in listed {
            let key = e.key.to_lowercase();
            if key == "commit.template" {
                entry = Some((e.value.clone(), e.scope));
            }
            if key == "core.commentchar" && e.value != "auto" && !e.value.is_empty() {
                comment_char = e.value.chars().next().map(String::from).unwrap_or_default();
            }
        }
        let none = CommitTemplateView {
            text: String::new(),
            source: CommitTemplateSource::None,
        };
        let (Some((value, scope)), Some(fs)) = (entry, self.fs.as_ref()) else {
            return Ok(none);
        };
        if value.is_empty() {
            return Ok(none);
        }
        let path = self.template_path(session.info.worktree.as_ref(), &value)?;
        let text = fs.read_text(std::path::Path::new(&path), o).await?;
        let source = if matches!(scope, ConfigScope::Local | ConfigScope::Worktree) {
            CommitTemplateSource::Repo
        } else {
            CommitTemplateSource::Global
        };
        Ok(CommitTemplateView {
            text: strip_template_comments(&text, &comment_char),
            source,
        })
    }

    fn template_path(&self, worktree: Option<&RepoPath>, value: &str) -> Result<String> {
        if value.starts_with("~/") || value == "~" {
            let Some(env) = &self.env else {
                return local_fail(
                    ErrorCode::NotFound,
                    "local.commit.templateHome",
                    "The home directory is unknown.",
                );
            };
            let home = env.home_dir().to_string_lossy().into_owned();
            let home = home.trim_end_matches(['\\', '/']);
            let rest = value.get(2..).unwrap_or("");
            return Ok(format!("{home}/{rest}"));
        }
        let Some(worktree) =
            worktree.filter(|_| !value.starts_with('/') && !is_windows_absolute(value))
        else {
            return Ok(value.to_owned());
        };
        let relative = value.strip_prefix("./").unwrap_or(value);
        Ok(RepoRelativePath::parse(relative).map_or_else(
            |_| value.to_owned(),
            |rel| worktree.join(&rel).as_str().to_owned(),
        ))
    }

    /// The message as it will be committed with `co_authors` (pure; see
    /// [`preview_trailers`](crate::preview_trailers)).
    pub fn preview_trailers(&self, message: &str, co_authors: &[Identity]) -> String {
        preview_trailers(message, co_authors)
    }
}

/// Options of [`BranchService::create`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BranchCreateRequest {
    /// Start point (default HEAD).
    pub start_point: Option<String>,
    /// Move an existing branch.
    pub force: bool,
    /// Set the upstream when the start point is a remote-tracking branch.
    pub track: bool,
}

/// Options of [`BranchService::checkout`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckoutRequest {
    /// What happens to local changes.
    pub policy: CheckoutPolicy,
    /// Create this branch at the target and switch to it.
    pub create_branch: Option<String>,
    /// Detach even when the target is a local branch.
    pub detach: bool,
}

/// Branches (F-055, F-056).
#[derive(Clone)]
pub struct BranchService {
    facade: CommandFacade,
}

impl fmt::Debug for BranchService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BranchService").finish_non_exhaustive()
    }
}

impl BranchService {
    /// The service over `deps.executor`.
    pub fn new(deps: LocalServiceDeps) -> Self {
        Self {
            facade: CommandFacade::new(deps),
        }
    }

    /// Creates a branch at `start_point` (default HEAD).
    ///
    /// # Errors
    ///
    /// The command's errors (`PreconditionFailed` when it exists without `force`).
    pub async fn create(
        &self,
        session: &Arc<RepositorySession>,
        name: &str,
        opts: &BranchCreateRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<BranchCreateResult>> {
        let p = BranchCreateParams {
            name: name.to_owned(),
            start_point: opts.start_point.clone(),
            force: opts.force,
            track: opts.track,
        };
        self.facade.run(session, "branch.create", &p, o).await
    }

    /// Deletes branches (with `remote`, remote-tracking refs such as `origin/x`).
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn delete(
        &self,
        session: &Arc<RepositorySession>,
        names: &[String],
        remote: bool,
        force: bool,
        o: &RunOptions,
    ) -> Result<CommandResult<BranchDeleteResult>> {
        let p = BranchDeleteParams {
            names: names.to_vec(),
            force,
            remote,
        };
        self.facade.run(session, "branch.delete", &p, o).await
    }

    /// Renames a branch (upstream and HEAD follow).
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn rename(
        &self,
        session: &Arc<RepositorySession>,
        from: &str,
        to: &str,
        force: bool,
        o: &RunOptions,
    ) -> Result<CommandResult<BranchRenameResult>> {
        let p = BranchRenameParams {
            from: from.to_owned(),
            to: to.to_owned(),
            force,
        };
        self.facade.run(session, "branch.rename", &p, o).await
    }

    /// Checks out a branch or revision; `policy` decides what happens to local changes
    /// (`Refuse`: fail with `UnstagedChanges`; `Autostash`; `Force`: discard, undoable).
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn checkout(
        &self,
        session: &Arc<RepositorySession>,
        target: &str,
        opts: &CheckoutRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<CheckoutResult>> {
        let p = CheckoutParams {
            target: target.to_owned(),
            policy: opts.policy,
            create_branch: opts.create_branch.clone(),
            detach: opts.detach,
        };
        self.facade.run(session, "branch.checkout", &p, o).await
    }

    /// Sets (`origin/main`) or removes (`None`) the upstream of `branch`.
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn set_upstream(
        &self,
        session: &Arc<RepositorySession>,
        branch: &str,
        upstream: Option<&str>,
        o: &RunOptions,
    ) -> Result<CommandResult<SetUpstreamResult>> {
        let p = SetUpstreamParams {
            branch: branch.to_owned(),
            upstream: upstream.map(str::to_owned),
        };
        self.facade.run(session, "branch.setUpstream", &p, o).await
    }
}

/// Options of [`TagService::create`] (TS `Partial<Omit<TagCreateParams, 'name'>>`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagCreateRequest {
    /// Target (default HEAD).
    pub target: Option<String>,
    /// Annotated tag message; lightweight when absent.
    pub message: Option<String>,
    /// Sign the tag.
    pub sign: Option<bool>,
    /// Replace an existing tag.
    pub force: bool,
}

/// Tags (F-057, F-061).
#[derive(Clone)]
pub struct TagService {
    facade: CommandFacade,
}

impl fmt::Debug for TagService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TagService").finish_non_exhaustive()
    }
}

impl TagService {
    /// The service over `deps.executor`.
    pub fn new(deps: LocalServiceDeps) -> Self {
        Self {
            facade: CommandFacade::new(deps),
        }
    }

    /// Creates a lightweight (no `message`) or annotated tag.
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn create(
        &self,
        session: &Arc<RepositorySession>,
        name: &str,
        opts: &TagCreateRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<TagResult>> {
        let p = TagCreateParams {
            name: name.to_owned(),
            target: opts.target.clone(),
            message: opts.message.clone(),
            sign: opts.sign,
            force: opts.force,
        };
        self.facade.run(session, "tag.create", &p, o).await
    }

    /// Deletes one tag or several.
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn delete(
        &self,
        session: &Arc<RepositorySession>,
        names: &[String],
        o: &RunOptions,
    ) -> Result<CommandResult<TagDeleteResult>> {
        let p = TagDeleteParams {
            names: names.to_vec(),
        };
        self.facade.run(session, "tag.delete", &p, o).await
    }

    /// Renames a tag (one command: create under the new name, delete the old one).
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn rename(
        &self,
        session: &Arc<RepositorySession>,
        from: &str,
        to: &str,
        o: &RunOptions,
    ) -> Result<CommandResult<TagResult>> {
        let p = TagRenameParams {
            from: from.to_owned(),
            to: to.to_owned(),
        };
        self.facade.run(session, "tag.rename", &p, o).await
    }

    /// Points a tag at another commit.
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn move_to(
        &self,
        session: &Arc<RepositorySession>,
        name: &str,
        target: &str,
        o: &RunOptions,
    ) -> Result<CommandResult<TagMoveResult>> {
        let p = TagMoveParams {
            name: name.to_owned(),
            target: target.to_owned(),
        };
        self.facade.run(session, "tag.move", &p, o).await
    }
}

/// Options of [`StashService::push`] (TS `Partial<StashPushParams>`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StashPushRequest {
    /// The message.
    pub message: Option<String>,
    /// Stash only these paths (native or repository-relative).
    pub paths: Option<Vec<String>>,
    /// Include untracked files.
    pub include_untracked: bool,
    /// Keep the index.
    pub keep_index: bool,
    /// Stash only staged changes.
    pub staged: bool,
}

/// Stashes (F-058, F-059, F-060).
#[derive(Clone)]
pub struct StashService {
    facade: CommandFacade,
}

impl fmt::Debug for StashService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StashService").finish_non_exhaustive()
    }
}

impl StashService {
    /// The service over `deps.executor`.
    pub fn new(deps: LocalServiceDeps) -> Self {
        Self {
            facade: CommandFacade::new(deps),
        }
    }

    /// The stash entries (newest first).
    ///
    /// # Errors
    ///
    /// Engine errors.
    pub async fn list(
        &self,
        session: &RepositorySession,
        o: &CallOptions,
    ) -> Result<Vec<StashRef>> {
        let mut list = session.engine.refs.stashes(&session.info, o).await?;
        list.sort_by_key(|s| s.index);
        Ok(list)
    }

    /// Stashes changes (partial with `paths`; `keep_index`, `staged`, `include_untracked`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for paths outside the worktree; the command's errors.
    pub async fn push(
        &self,
        session: &Arc<RepositorySession>,
        opts: &StashPushRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<StashPushResult>> {
        let paths = opts
            .paths
            .as_deref()
            .map(|p| to_repo_relative_vec(worktree_of(session), p))
            .transpose()?;
        let p = StashPushParams {
            message: opts.message.clone(),
            paths,
            include_untracked: opts.include_untracked,
            keep_index: opts.keep_index,
            staged: opts.staged,
        };
        self.facade.run(session, "stash.push", &p, o).await
    }

    /// Applies an entry (keeps it).
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn apply(
        &self,
        session: &Arc<RepositorySession>,
        index: u32,
        reinstate_index: bool,
        o: &RunOptions,
    ) -> Result<CommandResult<StashApplyResult>> {
        let p = StashApplyParams {
            index,
            reinstate_index,
        };
        self.facade.run(session, "stash.apply", &p, o).await
    }

    /// Applies and drops an entry (kept on conflict).
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn pop(
        &self,
        session: &Arc<RepositorySession>,
        index: u32,
        reinstate_index: bool,
        o: &RunOptions,
    ) -> Result<CommandResult<StashApplyResult>> {
        let p = StashApplyParams {
            index,
            reinstate_index,
        };
        self.facade.run(session, "stash.pop", &p, o).await
    }

    /// Drops one entry or several (bulk); undo puts them back at their positions.
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn drop(
        &self,
        session: &Arc<RepositorySession>,
        indices: &[u32],
        o: &RunOptions,
    ) -> Result<CommandResult<StashDropResult>> {
        let p = StashDropParams {
            indices: indices.to_vec(),
        };
        self.facade.run(session, "stash.drop", &p, o).await
    }

    /// Restores single files from an entry.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for paths outside the worktree; the command's errors.
    pub async fn apply_paths(
        &self,
        session: &Arc<RepositorySession>,
        index: u32,
        paths: &LocalPathList,
        staged: bool,
        o: &RunOptions,
    ) -> Result<CommandResult<StashApplyResult>> {
        let paths = paths_or_dot(to_repo_relative_list(worktree_of(session), paths)?);
        let p = StashApplyPathsParams {
            index,
            paths,
            staged,
        };
        self.facade.run(session, "stash.applyPaths", &p, o).await
    }

    /// Changes an entry's message, keeping its position.
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn rename(
        &self,
        session: &Arc<RepositorySession>,
        index: u32,
        message: &str,
        o: &RunOptions,
    ) -> Result<CommandResult<StashRenameResult>> {
        let p = StashRenameParams {
            index,
            message: message.to_owned(),
        };
        self.facade.run(session, "stash.rename", &p, o).await
    }
}

/// Options of [`HistorySafetyService::revert`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RevertRequest {
    /// Leave the revert uncommitted.
    pub no_commit: bool,
    /// The mainline parent of merges.
    pub mainline: Option<u32>,
}

/// Reset and revert (F-062, F-063).
#[derive(Clone)]
pub struct HistorySafetyService {
    facade: CommandFacade,
}

impl fmt::Debug for HistorySafetyService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistorySafetyService")
            .finish_non_exhaustive()
    }
}

impl HistorySafetyService {
    /// The service over `deps.executor`.
    pub fn new(deps: LocalServiceDeps) -> Self {
        Self {
            facade: CommandFacade::new(deps),
        }
    }

    /// Moves the branch (or detached HEAD) to `target`; `mode` decides index and worktree.
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn reset(
        &self,
        session: &Arc<RepositorySession>,
        target: &str,
        mode: LocalResetMode,
        o: &RunOptions,
    ) -> Result<CommandResult<ResetResult>> {
        let p = ResetParams {
            target: target.to_owned(),
            mode,
        };
        self.facade.run(session, "reset", &p, o).await
    }

    /// Reverts commits (a merge needs `mainline`).
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn revert(
        &self,
        session: &Arc<RepositorySession>,
        oids: &[Oid],
        opts: RevertRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<RevertResult>> {
        let p = RevertParams {
            oids: oids.iter().map(|x| x.as_str().to_owned()).collect(),
            no_commit: opts.no_commit,
            mainline: opts.mainline,
        };
        self.facade.run(session, "revert", &p, o).await
    }
}

/// Options of [`WorktreeService::add`] (TS `Partial<WorktreeAddParams> & { path }`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeAddRequest {
    /// Native absolute path of the new worktree.
    pub path: String,
    /// Check out this existing branch.
    pub branch: Option<String>,
    /// Create this branch.
    pub new_branch: Option<String>,
    /// Start point.
    pub commitish: Option<String>,
    /// Whether the new branch follows the remote branch it starts at (`None`: git decides).
    pub track: Option<bool>,
    /// Detached HEAD.
    pub detach: bool,
    /// Force.
    pub force: bool,
    /// Refuse a folder inside a worktree of this repository where nothing ignores it.
    pub outside: bool,
}

/// Options of [`WorktreeService::remove`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeRemoveRequest {
    /// The worktree.
    pub path: String,
    /// Remove even with local changes or a lock.
    pub force: bool,
    /// Also delete its branch.
    pub delete_branch: bool,
    /// Delete the branch even when only it holds some commits.
    pub force_delete_branch: bool,
    /// The fingerprint of the loss that was agreed to: with another one nothing is removed.
    pub agreed: Option<String>,
}

/// Linked worktrees (F-066).
#[derive(Clone)]
pub struct WorktreeService {
    facade: CommandFacade,
    fs: Arc<dyn FileSystemPort>,
}

impl fmt::Debug for WorktreeService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorktreeService").finish_non_exhaustive()
    }
}

fn reader(session: &RepositorySession) -> WorktreeReader<'_> {
    WorktreeReader {
        repo: &session.info,
        discovery: session.engine.discovery.as_ref(),
        status: session.engine.status.as_ref(),
        log: session.engine.log.as_ref(),
        diff: session.engine.diff.as_ref(),
    }
}

impl WorktreeService {
    /// The service over `deps.executor`; `fs` looks for what git does not report.
    pub fn new(deps: LocalServiceDeps, fs: Arc<dyn FileSystemPort>) -> Self {
        Self {
            facade: CommandFacade::new(deps),
            fs,
        }
    }

    /// Every worktree of the repository (the main one included).
    ///
    /// # Errors
    ///
    /// `Unsupported` when the engine has no worktree port; engine errors.
    pub async fn list(
        &self,
        session: &RepositorySession,
        o: &CallOptions,
    ) -> Result<Vec<Worktree>> {
        let Some(port) = &session.engine.worktree else {
            return local_fail(
                ErrorCode::Unsupported,
                "local.worktree.unsupported",
                "Worktrees are not supported.",
            );
        };
        port.list(&session.info, o).await
    }

    /// The changes of the worktree at `path`, one [`list`](Self::list) named. It needs no
    /// session of its own.
    ///
    /// # Errors
    ///
    /// `NotFound` when the folder is missing, `PreconditionFailed` when it is no longer
    /// connected to the repository; engine errors.
    pub async fn changes(
        &self,
        session: &RepositorySession,
        path: &str,
        o: &CallOptions,
    ) -> Result<WorktreeChanges> {
        reader(session).changes(path, o).await
    }

    /// What `git worktree list` does not say about `wt`, one [`list`](Self::list) named. A part
    /// that can't be read is left out.
    pub async fn facts(
        &self,
        session: &RepositorySession,
        wt: &Worktree,
        o: &CallOptions,
    ) -> WorktreeFacts {
        let mut facts = WorktreeFacts {
            held_branch: held_branch(self.fs.as_ref(), wt, o).await,
            foreign: is_foreign(self.fs.as_ref(), &session.info, wt, o).await,
            ..WorktreeFacts::default()
        };
        if wt.prunable.is_none() {
            return facts;
        }
        let reader = reader(session);
        if let (None, Some(head)) = (&wt.branch, &wt.head) {
            facts.loose_commits = reader.lost_commits(head, None, o).await.ok();
        }
        facts.set_aside = self.set_aside_by_missing(reader, wt, o).await.ok();
        facts
    }

    async fn set_aside_by_missing(
        &self,
        reader: WorktreeReader<'_>,
        wt: &Worktree,
        o: &CallOptions,
    ) -> Result<Vec<SetAside>> {
        let fs = self.fs.as_ref();
        match reader.git_dir_of_missing(fs, wt, o).await? {
            Some(git_dir) => reader.set_aside(fs, reader.repo, &git_dir, o).await,
            None => Ok(Vec::new()),
        }
    }

    /// What is lost when the worktree at `path` is removed. Reads only.
    ///
    /// # Errors
    ///
    /// `NotFound` when git does not know the worktree, `PreconditionFailed` when its folder is
    /// no longer connected to the repository; engine and file errors. A caller that gets an
    /// error does not know what would be lost, so it must not use force.
    pub async fn loss(
        &self,
        session: &RepositorySession,
        path: &str,
        o: &CallOptions,
    ) -> Result<WorktreeLoss> {
        let listed = self.list(session, o).await?;
        let Some(wt) = listed.iter().find(|w| same_path(w.path.as_str(), path)) else {
            return local_fail(
                ErrorCode::NotFound,
                "local.worktree.missing",
                "No such worktree.",
            );
        };
        reader(session).loss(self.fs.as_ref(), &listed, wt, o).await
    }

    /// Adds a worktree at a native absolute path.
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn add(
        &self,
        session: &Arc<RepositorySession>,
        opts: &WorktreeAddRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<WorktreeAddResult>> {
        let p = WorktreeAddParams {
            path: opts.path.clone(),
            branch: opts.branch.clone(),
            new_branch: opts.new_branch.clone(),
            commitish: opts.commitish.clone(),
            track: opts.track,
            detach: opts.detach,
            force: opts.force,
            outside: opts.outside,
        };
        self.facade.run(session, "worktree.add", &p, o).await
    }

    /// Removes a linked worktree (optionally its branch).
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn remove(
        &self,
        session: &Arc<RepositorySession>,
        opts: &WorktreeRemoveRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<WorktreeRemoveResult>> {
        let p = WorktreeRemoveParams {
            path: opts.path.clone(),
            force: opts.force,
            delete_branch: opts.delete_branch,
            force_delete_branch: opts.force_delete_branch,
            agreed: opts.agreed.clone(),
        };
        self.facade.run(session, "worktree.remove", &p, o).await
    }

    /// Locks a worktree against pruning.
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn lock(
        &self,
        session: &Arc<RepositorySession>,
        path: &str,
        reason: Option<&str>,
        o: &RunOptions,
    ) -> Result<CommandResult<WorktreeLockResult>> {
        let p = WorktreeLockParams {
            path: path.to_owned(),
            reason: reason.map(str::to_owned),
        };
        self.facade.run(session, "worktree.lock", &p, o).await
    }

    /// Unlocks a worktree.
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn unlock(
        &self,
        session: &Arc<RepositorySession>,
        path: &str,
        o: &RunOptions,
    ) -> Result<CommandResult<WorktreeLockResult>> {
        let p = WorktreePathParams {
            path: path.to_owned(),
        };
        self.facade.run(session, "worktree.unlock", &p, o).await
    }

    /// Makes git forget the missing worktrees `paths`, and no other one (not undoable).
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn prune(
        &self,
        session: &Arc<RepositorySession>,
        paths: &[String],
        o: &RunOptions,
    ) -> Result<CommandResult<()>> {
        let p = WorktreePruneParams {
            paths: paths.to_vec(),
        };
        self.facade.run(session, "worktree.prune", &p, o).await
    }
}

/// Options of [`SubmoduleService::add`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubmoduleAddRequest {
    /// The clone URL or path.
    pub url: String,
    /// Where it goes (native or repository-relative).
    pub path: String,
    /// Its name.
    pub name: Option<String>,
    /// The branch to track.
    pub branch: Option<String>,
}

/// Options of [`SubmoduleService::update`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubmoduleUpdateRequest {
    /// Restrict to these paths (native or repository-relative).
    pub paths: Option<Vec<String>>,
    /// Initialise first (default true).
    pub init: Option<bool>,
    /// Recurse into nested submodules.
    pub recursive: bool,
}

/// Submodules (F-067).
#[derive(Clone)]
pub struct SubmoduleService {
    facade: CommandFacade,
}

impl fmt::Debug for SubmoduleService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubmoduleService").finish_non_exhaustive()
    }
}

impl SubmoduleService {
    /// The service over `deps.executor`.
    pub fn new(deps: LocalServiceDeps) -> Self {
        Self {
            facade: CommandFacade::new(deps),
        }
    }

    /// The submodules of the repository.
    ///
    /// # Errors
    ///
    /// `Unsupported` when the engine has no submodule port; engine errors.
    pub async fn list(
        &self,
        session: &RepositorySession,
        o: &CallOptions,
    ) -> Result<Vec<Submodule>> {
        let Some(port) = &session.engine.submodule else {
            return local_fail(
                ErrorCode::Unsupported,
                "local.submodule.unsupported",
                "Submodules are not supported.",
            );
        };
        port.list(&session.info, o).await
    }

    /// Adds a submodule (clones `url` at `path`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a path outside the worktree; the command's errors.
    pub async fn add(
        &self,
        session: &Arc<RepositorySession>,
        opts: &SubmoduleAddRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<SubmoduleResult>> {
        let path = to_repo_relative(worktree_of(session), &opts.path)?;
        let p = SubmoduleAddParams {
            url: opts.url.clone(),
            path,
            name: opts.name.clone(),
            branch: opts.branch.clone(),
        };
        self.facade.run(session, "submodule.add", &p, o).await
    }

    /// Registers submodules (all, or `paths`) in the local config.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for paths outside the worktree; the command's errors.
    pub async fn init(
        &self,
        session: &Arc<RepositorySession>,
        paths: Option<&[String]>,
        o: &RunOptions,
    ) -> Result<CommandResult<SubmoduleInitResult>> {
        let paths = paths
            .map(|p| to_repo_relative_vec(worktree_of(session), p))
            .transpose()?;
        self.facade
            .run(session, "submodule.init", &SubmoduleInitParams { paths }, o)
            .await
    }

    /// Clones/checks out submodules at their recorded commits (not undoable).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for paths outside the worktree; the command's errors.
    pub async fn update(
        &self,
        session: &Arc<RepositorySession>,
        opts: &SubmoduleUpdateRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<()>> {
        let paths = opts
            .paths
            .as_deref()
            .map(|p| to_repo_relative_vec(worktree_of(session), p))
            .transpose()?;
        let p = SubmoduleUpdateParams {
            paths,
            init: opts.init.unwrap_or(true),
            recursive: opts.recursive,
        };
        self.facade.run(session, "submodule.update", &p, o).await
    }

    /// Removes a submodule completely.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a path outside the worktree; the command's errors.
    pub async fn remove(
        &self,
        session: &Arc<RepositorySession>,
        path: &str,
        o: &RunOptions,
    ) -> Result<CommandResult<SubmoduleResult>> {
        let path = to_repo_relative(worktree_of(session), path)?;
        self.facade
            .run(
                session,
                "submodule.remove",
                &SubmoduleRemoveParams { path },
                o,
            )
            .await
    }
}

/// `.gitignore`, `.git/info/exclude` and stop tracking (F-051).
#[derive(Clone)]
pub struct IgnoreService {
    facade: CommandFacade,
}

impl fmt::Debug for IgnoreService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IgnoreService").finish_non_exhaustive()
    }
}

impl IgnoreService {
    /// The service over `deps.executor`.
    pub fn new(deps: LocalServiceDeps) -> Self {
        Self {
            facade: CommandFacade::new(deps),
        }
    }

    /// Adds a pattern to the root or a nested `.gitignore`, or to `.git/info/exclude`.
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn ignore(
        &self,
        session: &Arc<RepositorySession>,
        pattern: &str,
        file: IgnoreFile,
        o: &RunOptions,
    ) -> Result<CommandResult<IgnoreAddResult>> {
        let p = IgnoreAddParams {
            pattern: pattern.to_owned(),
            file,
        };
        self.facade.run(session, "ignore.add", &p, o).await
    }

    /// Removes paths from the index, keeping the files.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for paths outside the worktree; the command's errors.
    pub async fn stop_tracking(
        &self,
        session: &Arc<RepositorySession>,
        paths: &LocalPathList,
        o: &RunOptions,
    ) -> Result<CommandResult<()>> {
        let paths = paths_or_dot(to_repo_relative_list(worktree_of(session), paths)?);
        self.facade
            .run(
                session,
                "ignore.stopTracking",
                &StopTrackingParams { paths },
                o,
            )
            .await
    }
}

/// Hooks of a repository and where they come from (TS `HooksView`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct HooksView {
    /// Absolute hooks directory.
    pub path: String,
    /// `core.hooksPath` in the local config (`None`: default directory or set elsewhere).
    pub configured: Option<String>,
    /// The hooks.
    pub hooks: Vec<HookInfo>,
}

/// Hooks management (F-065).
#[derive(Clone)]
pub struct HooksService {
    facade: CommandFacade,
}

impl fmt::Debug for HooksService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HooksService").finish_non_exhaustive()
    }
}

impl HooksService {
    /// The service over `deps.executor`.
    pub fn new(deps: LocalServiceDeps) -> Self {
        Self {
            facade: CommandFacade::new(deps),
        }
    }

    /// The hooks directory and its hooks.
    ///
    /// # Errors
    ///
    /// `Unsupported` when the engine has no hooks port; engine errors.
    pub async fn list(&self, session: &RepositorySession, o: &CallOptions) -> Result<HooksView> {
        let Some(port) = &session.engine.hooks else {
            return local_fail(
                ErrorCode::Unsupported,
                "local.hooks.unsupported",
                "Hooks are not supported.",
            );
        };
        let path = port.hooks_path(&session.info, o).await?;
        let hooks = port.list(&session.info, o).await?;
        let config = session.engine.config.list(Some(&session.info), o).await?;
        let configured = config
            .into_iter()
            .filter(|e| e.scope == ConfigScope::Local && e.key.to_lowercase() == "core.hookspath")
            .map(|e| e.value)
            .next_back();
        Ok(HooksView {
            path: path.to_string_lossy().into_owned(),
            configured,
            hooks,
        })
    }

    /// Sets `core.hooksPath` in the local config (`None` unsets it).
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn set_hooks_path(
        &self,
        session: &Arc<RepositorySession>,
        path: Option<&str>,
        o: &RunOptions,
    ) -> Result<CommandResult<HooksPathResult>> {
        let p = HooksPathParams {
            path: path.map(str::to_owned),
        };
        self.facade.run(session, "hooks.setHooksPath", &p, o).await
    }

    /// Enables or disables one hook.
    ///
    /// # Errors
    ///
    /// The command's errors.
    pub async fn set_enabled(
        &self,
        session: &Arc<RepositorySession>,
        name: &str,
        enabled: bool,
        o: &RunOptions,
    ) -> Result<CommandResult<HooksEnabledResult>> {
        let p = HooksEnabledParams {
            name: name.to_owned(),
            enabled,
        };
        self.facade.run(session, "hooks.setEnabled", &p, o).await
    }
}
