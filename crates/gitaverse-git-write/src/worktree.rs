//! `WorktreeCli`: linked worktrees (F-066). Port of `write/worktree.ts`.

use std::path::Path;
use std::sync::{Arc, LazyLock};

use gitaverse_domain::{RepoPath, RepositoryInfo, Worktree};
use gitaverse_git_exec::GitCommandBuilder;
use gitaverse_git_parsers::WorktreeListParser;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, DetailValue, ErrorCode, Message, MessageParam, Result,
};
use gitaverse_ports::{Platform, WorktreeAddOptions, WorktreePort, WorktreeRemoveOptions};

use crate::internal::{
    Refinement, WriteContext, engine_error, invalid_argument, short_name, stderr_of, with_message,
};

static WORKTREE_RULES: LazyLock<[Refinement; 8]> = LazyLock::new(|| {
    [
        Refinement::new(
            "error.git.worktreeDirty",
            r"contains modified or untracked files, use --force to delete it",
            false,
            ErrorCode::UnstagedChanges,
            "The worktree has local changes.",
        ),
        Refinement::new(
            "error.git.worktreeLocked",
            r"^fatal: cannot (?:remove|move) a locked working tree",
            true,
            ErrorCode::PreconditionFailed,
            "The worktree is locked.",
        )
        .reason("locked"),
        Refinement::new(
            "error.git.worktreeAlreadyLocked",
            r"^fatal: '[^']*' is already locked",
            true,
            ErrorCode::PreconditionFailed,
            "The worktree is already locked.",
        )
        .reason("alreadyLocked"),
        Refinement::new(
            "error.git.worktreeNotLocked",
            r"^fatal: '[^']*' is not locked",
            true,
            ErrorCode::PreconditionFailed,
            "The worktree is not locked.",
        )
        .reason("notLocked"),
        Refinement::new(
            "error.git.worktreeMain",
            r"^fatal: '[^']*' is a main working tree",
            true,
            ErrorCode::PreconditionFailed,
            "The main worktree cannot be removed or locked.",
        )
        .reason("mainWorktree"),
        Refinement::new(
            "error.git.worktreePathExists",
            r"^fatal: '[^']*' already exists",
            true,
            ErrorCode::PreconditionFailed,
            "The worktree path already exists.",
        )
        .reason("alreadyExists")
        .from_codes(&[ErrorCode::GitFailed, ErrorCode::PreconditionFailed]),
        Refinement::new(
            "error.git.worktreePathDenied",
            r"^fatal: could not create [^\n]*: Permission denied$",
            true,
            ErrorCode::Io,
            "You have no permission to write in this place. Choose another folder.",
        )
        .from_codes(&[ErrorCode::GitFailed, ErrorCode::Io]),
        Refinement::new(
            "error.git.worktreePathInFile",
            r"^fatal: could not create [^\n]*: Not a directory$",
            true,
            ErrorCode::Io,
            "A part of this path is a file, not a folder. Choose another folder.",
        )
        .from_codes(&[ErrorCode::GitFailed, ErrorCode::Io]),
    ]
});

/// Git's own words for a failure that only has a general message ("A file system error
/// occurred."): its last `fatal:` or `error:` line.
fn in_gits_words(error: AppError) -> AppError {
    let refined = error.message().key.starts_with("error.git.worktree");
    if refined || !matches!(error.code(), ErrorCode::GitFailed | ErrorCode::Io) {
        return error;
    }
    let lines = || stderr_of(&error).lines().map(str::trim);
    let said = lines()
        .filter_map(|l| {
            l.strip_prefix("fatal: ")
                .or_else(|| l.strip_prefix("error: "))
        })
        .next_back()
        .or_else(|| lines().rfind(|l| !l.is_empty() && !l.starts_with("hint:")))
        .map(str::to_owned);
    match said {
        None => error,
        Some(said) => with_message(
            &error,
            error.code(),
            Message::new("error.git.worktreeRefused", "Git refused: {said}")
                .with_param("said", said),
        ),
    }
}

/// Git CLI implementation of [`WorktreePort`].
#[derive(Debug, Clone)]
pub(crate) struct WorktreeCli {
    ctx: Arc<WriteContext>,
}

impl WorktreeCli {
    pub(crate) fn new(ctx: Arc<WriteContext>) -> Self {
        Self { ctx }
    }

    /// The path as given, when it is absolute on the installation's platform.
    fn check_path<'p>(&self, path: &'p RepoPath) -> Result<&'p str> {
        let p = path.as_str();
        if p.contains('\0') || !self.ctx.path().is_absolute(p) {
            return Err(invalid_argument(
                "error.write.worktreePath",
                "A worktree path must be absolute.",
                &[],
            ));
        }
        Ok(p)
    }

    /// `git worktree list --porcelain -z`, main worktree first. Git repeats the spelling a
    /// folder was added with (`/work/Site` for `/Work/site` on a disk that ignores case); every
    /// folder that exists is listed under its real name, the one its own repository reports, so
    /// callers can compare them. A folder that was replaced by a link to another worktree keeps
    /// git's spelling: under its real name it would be that other one.
    async fn list_impl(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<Vec<Worktree>> {
        let out = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("worktree list")
                    .flag("--porcelain")
                    .flag("-z"),
                opts,
                &[],
            )
            .await?;
        let mut all = WorktreeListParser::new().parse_all(&out.stdout)?;
        if self.ctx.deps().installation.platform == Platform::Win32 {
            // Git writes `C:/work` there and the file system answers `C:\\work`.
            return Ok(all);
        }
        let mut real = Vec::with_capacity(all.len());
        for w in &all {
            let path = Path::new(w.path.as_str());
            real.push(match self.ctx.fs().realpath(path, opts).await {
                Ok(found) if w.prunable.is_none() => RepoPath::parse(&found.to_string_lossy()).ok(),
                _ => None,
            });
        }
        let same = |a: &RepoPath, b: &RepoPath| a.as_str().eq_ignore_ascii_case(b.as_str());
        for i in 0..all.len() {
            let Some(found) = &real[i] else { continue };
            let elsewhere = !same(&all[i].path, found)
                && real
                    .iter()
                    .enumerate()
                    .any(|(j, other)| j != i && other.as_ref() == Some(found));
            if !elsewhere {
                all[i].path = found.clone();
            }
        }
        Ok(all)
    }

    /// The canonical form of a path for comparisons (real path when it exists).
    async fn canonical(&self, path: &str, opts: &CallOptions) -> String {
        let p = match self.ctx.fs().realpath(Path::new(path), opts).await {
            Ok(real) => real.to_string_lossy().into_owned(),
            Err(_) => self.ctx.path().resolve_absolute(path),
        };
        if self.ctx.deps().installation.platform == Platform::Linux {
            p
        } else {
            p.to_lowercase()
        }
    }

    async fn find(
        &self,
        repo: &RepositoryInfo,
        path: &str,
        opts: &CallOptions,
    ) -> Result<Worktree> {
        let all = self.list_impl(repo, opts).await?;
        if let Some(w) = all.iter().find(|w| w.path.as_str() == path) {
            return Ok(w.clone());
        }
        let wanted = self.canonical(path, opts).await;
        for w in all {
            if self.canonical(w.path.as_str(), opts).await == wanted {
                return Ok(w);
            }
        }
        Err(engine_error(
            ErrorCode::NotFound,
            "error.write.worktreeMissing",
            "No worktree at {path}.",
            vec![("path", DetailValue::from(path))],
            &[("path", MessageParam::from(path))],
        ))
    }

    /// `git worktree add [-f] [--detach] [-b <new>] <path> [<branch>|<commitish>]`; returns the
    /// new worktree as `list` reports it.
    async fn add_impl(
        &self,
        repo: &RepositoryInfo,
        add: &WorktreeAddOptions,
        opts: &CallOptions,
    ) -> Result<Worktree> {
        let path = self.check_path(&add.path)?;
        if add.branch.is_some() && add.new_branch.is_some() {
            return Err(invalid_argument(
                "error.write.worktreeBranches",
                "Give either an existing or a new branch.",
                &[],
            ));
        }
        if add.detach && (add.branch.is_some() || add.new_branch.is_some()) {
            return Err(invalid_argument(
                "error.write.worktreeDetachBranch",
                "A detached worktree has no branch.",
                &[],
            ));
        }
        let mut b = self.ctx.git(repo).sub("worktree add").flag("-q");
        if add.force {
            b = b.flag("-f");
        }
        if add.detach {
            b = b.flag("--detach");
        }
        if let Some(created) = &add.new_branch {
            b = match add.track {
                Some(true) => b.flag("--track"),
                Some(false) => b.flag("--no-track"),
                None => b,
            };
            b = b.opt("-b", &short_name(created, "refs/heads/")?);
        }
        b = b.arg(path);
        if let Some(branch) = &add.branch {
            b = b.arg(&short_name(branch, "refs/heads/")?);
        } else if let Some(commitish) = &add.commitish {
            b = b.rev(commitish);
        }
        // The checkout of a large repository and the hooks after it take as long as they take:
        // stopping git halfway would leave half a worktree.
        self.exec(b.no_timeout(), opts).await?;
        self.find(repo, path, opts).await
    }

    /// Runs a worktree command, with git's own reason when it refuses.
    async fn exec(&self, b: GitCommandBuilder, opts: &CallOptions) -> Result<()> {
        self.ctx
            .exec(b, opts, &*WORKTREE_RULES)
            .await
            .map_err(in_gits_words)
    }

    /// `git worktree remove [--force] <path>`. Without force git keeps a folder with new files,
    /// but a user who set `status.showUntrackedFiles=no` would lose them without a word: that
    /// setting does not count here.
    async fn remove_impl(
        &self,
        repo: &RepositoryInfo,
        path: &RepoPath,
        remove: &WorktreeRemoveOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        let p = self.check_path(path)?;
        let mut b = self
            .ctx
            .git(repo)
            .config("status.showUntrackedFiles", "all")
            .sub("worktree remove");
        if remove.force {
            b = b.flag("--force");
        }
        self.exec(b.arg(p).no_timeout(), opts).await
    }

    /// `git worktree lock [--reason <reason>] <path>`.
    async fn lock_impl(
        &self,
        repo: &RepositoryInfo,
        path: &RepoPath,
        reason: Option<&str>,
        opts: &CallOptions,
    ) -> Result<()> {
        let p = self.check_path(path)?;
        let mut b = self.ctx.git(repo).sub("worktree lock");
        if let Some(reason) = reason.filter(|r| !r.is_empty()) {
            b = b.opt("--reason", reason);
        }
        self.exec(b.arg(p), opts).await
    }

    /// `git worktree unlock <path>`.
    async fn unlock_impl(
        &self,
        repo: &RepositoryInfo,
        path: &RepoPath,
        opts: &CallOptions,
    ) -> Result<()> {
        let p = self.check_path(path)?;
        self.exec(self.ctx.git(repo).sub("worktree unlock").arg(p), opts)
            .await
    }

    /// `git worktree remove <path>` for a folder that isn't there, which forgets that worktree
    /// alone. The folder may come back in the last moment (a disk that is connected again), and
    /// git would delete it then: before it does, it asks `git status` whether the folder is
    /// clean, and a value that only `status` reads makes that fail. So nothing is ever deleted.
    async fn forget_impl(
        &self,
        repo: &RepositoryInfo,
        path: &RepoPath,
        opts: &CallOptions,
    ) -> Result<()> {
        let p = self.check_path(path)?;
        let b = self
            .ctx
            .git(repo)
            .config("status.showUntrackedFiles", "never-delete")
            .sub("worktree remove");
        self.exec(b.arg(p), opts).await
    }

    /// `git worktree prune`.
    async fn prune_impl(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<()> {
        self.ctx
            .exec(self.ctx.git(repo).sub("worktree prune"), opts, &[])
            .await
    }
}

impl WorktreePort for WorktreeCli {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Worktree>>> {
        Box::pin(self.list_impl(repo, opts))
    }

    fn add<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        add: &'a WorktreeAddOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Worktree>> {
        Box::pin(self.add_impl(repo, add, opts))
    }

    fn remove<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        remove: &'a WorktreeRemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.remove_impl(repo, path, remove, opts))
    }

    fn lock<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        reason: Option<&'a str>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.lock_impl(repo, path, reason, opts))
    }

    fn unlock<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.unlock_impl(repo, path, opts))
    }

    fn forget<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.forget_impl(repo, path, opts))
    }

    fn prune<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.prune_impl(repo, opts))
    }
}
