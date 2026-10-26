//! `WorkingTreeCli`: staging, patches, discarding, cleaning and restoring (F-040, F-041, F-042,
//! F-045, F-046, F-051). Port of `write/working-tree.ts`.

use std::sync::{Arc, LazyLock};

use gitaverse_domain::{RepoRelativePath, RepositoryInfo, Revspec};
use gitaverse_git_parsers::unquote_c_path;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    ApplyPatchOptions, CleanOptions, PathSelection, PathSides, Pathspec, WorkingTreePort,
};
use regex::Regex;

use crate::internal::{Refinement, WriteContext, invalid_argument, text};

static APPLY_RULES: LazyLock<[Refinement; 3]> = LazyLock::new(|| {
    [
        Refinement::new(
            "error.git.patchEmpty",
            r"^error: No valid patches in input",
            true,
            ErrorCode::InvalidArgument,
            "The patch is empty or malformed.",
        ),
        Refinement::new(
            "error.git.patchCorrupt",
            r"^error: corrupt patch at line",
            true,
            ErrorCode::InvalidArgument,
            "The patch is malformed.",
        ),
        Refinement::new(
            "error.git.patchDoesNotApply",
            r"^error: [^\n]*: (?:does not exist in index|already exists in (?:index|working directory)|does not match index|No such file or directory)$",
            true,
            ErrorCode::Conflict,
            "The patch does not apply.",
        ),
    ]
});

static ADD_RULES: LazyLock<[Refinement; 1]> = LazyLock::new(|| {
    [Refinement::new(
        "error.git.pathIgnored",
        r"^The following paths are ignored by one of your \.gitignore files",
        true,
        ErrorCode::PreconditionFailed,
        "A path is ignored by .gitignore.",
    )
    .reason("ignored")]
});

static CLEAN_LINE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:Would remove|Removing) (.*)$").ok());

/// Parses the `Removing x` / `Would remove x` lines of `git clean` (C-quoted when needed).
pub(crate) fn parse_clean_output(out: &[u8]) -> Vec<RepoRelativePath> {
    let Some(re) = CLEAN_LINE.as_ref() else {
        return Vec::new();
    };
    text(out)
        .split('\n')
        .filter_map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let quoted = re.captures(line)?.get(1)?.as_str();
            RepoRelativePath::parse(&unquote_c_path(quoted.as_bytes()).path).ok()
        })
        .collect()
}

/// Git CLI implementation of [`WorkingTreePort`].
#[derive(Debug, Clone)]
pub(crate) struct WorkingTreeCli {
    ctx: Arc<WriteContext>,
}

impl WorkingTreeCli {
    pub(crate) fn new(ctx: Arc<WriteContext>) -> Self {
        Self { ctx }
    }

    /// `git add -A [-- paths]`: stages modifications, additions and deletions.
    async fn stage_impl(
        &self,
        repo: &RepositoryInfo,
        paths: &PathSelection,
        opts: &CallOptions,
    ) -> Result<()> {
        let mut b = self.ctx.git(repo).sub("add").flag("-A");
        match paths {
            PathSelection::Paths(p) if p.is_empty() => return Ok(()),
            PathSelection::Paths(p) => b = b.pathspecs(p),
            PathSelection::All => {}
        }
        self.ctx.exec(b, opts, &*ADD_RULES).await
    }

    /// `git restore --staged -- paths` (`git reset -q` for everything); in a repository without
    /// commits `git rm --cached -r -q`, which removes the paths from the index.
    async fn unstage_impl(
        &self,
        repo: &RepositoryInfo,
        paths: &PathSelection,
        opts: &CallOptions,
    ) -> Result<()> {
        if matches!(paths, PathSelection::Paths(p) if p.is_empty()) {
            return Ok(());
        }
        if self.ctx.head_oid(repo, opts).await?.is_none() {
            return self.unstage_unborn(repo, paths, opts).await;
        }
        match paths {
            PathSelection::All => {
                self.ctx
                    .exec(self.ctx.git(repo).sub("reset").flag("-q"), opts, &[])
                    .await
            }
            PathSelection::Paths(p) => {
                self.ctx
                    .exec(
                        self.ctx
                            .git(repo)
                            .sub("restore")
                            .flag("--staged")
                            .pathspecs(p),
                        opts,
                        &[],
                    )
                    .await
            }
        }
    }

    async fn unstage_unborn(
        &self,
        repo: &RepositoryInfo,
        paths: &PathSelection,
        opts: &CallOptions,
    ) -> Result<()> {
        let all = [Pathspec::new(".")];
        let specs: &[Pathspec] = match paths {
            PathSelection::All => &all,
            PathSelection::Paths(p) => p,
        };
        self.ctx
            .exec(
                self.ctx
                    .git(repo)
                    .sub("rm")
                    .flag("--cached")
                    .flag("-r")
                    .flag("-q")
                    .flag("--ignore-unmatch")
                    .pathspecs(specs),
                opts,
                &[],
            )
            .await
    }

    /// `git apply [--cached|--index] [--reverse] [--check] -` with the patch on stdin.
    async fn apply_patch_impl(
        &self,
        repo: &RepositoryInfo,
        patch: &str,
        apply: &ApplyPatchOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        if !apply.index && !apply.worktree {
            return Err(invalid_argument(
                "error.write.applyTarget",
                "A patch must be applied to the index, the worktree or both.",
                &[],
            ));
        }
        if patch.is_empty() {
            return Err(invalid_argument(
                "error.write.patchEmpty",
                "The patch is empty.",
                &[],
            ));
        }
        let mut b = self.ctx.git(repo).sub("apply");
        if apply.index {
            b = b.flag(if apply.worktree {
                "--index"
            } else {
                "--cached"
            });
        }
        if apply.reverse {
            b = b.flag("--reverse");
        }
        if apply.check {
            b = b.flag("--check");
        }
        // Without a file argument git apply reads the patch from stdin.
        b = b.flag("--whitespace=nowarn").stdin(patch);
        self.ctx.exec(b, opts, &*APPLY_RULES).await
    }

    /// Staged and worktree: `git restore --source=HEAD --staged --worktree` (unborn HEAD:
    /// `git rm -f`, the paths only exist as additions); worktree only: `git restore
    /// --worktree` (from the index); staged only: like `unstage`.
    async fn discard_impl(
        &self,
        repo: &RepositoryInfo,
        paths: &[Pathspec],
        sides: &PathSides,
        opts: &CallOptions,
    ) -> Result<()> {
        if !sides.staged && !sides.worktree {
            return Err(invalid_argument(
                "error.write.discardSides",
                "Choose the staged side, the worktree or both.",
                &[],
            ));
        }
        if paths.is_empty() {
            return Ok(());
        }
        if !sides.worktree {
            return self
                .unstage_impl(repo, &PathSelection::Paths(paths.to_vec()), opts)
                .await;
        }
        if !sides.staged {
            return self
                .ctx
                .exec(
                    self.ctx
                        .git(repo)
                        .sub("restore")
                        .flag("--worktree")
                        .pathspecs(paths),
                    opts,
                    &[],
                )
                .await;
        }
        if self.ctx.head_oid(repo, opts).await?.is_none() {
            return self
                .ctx
                .exec(
                    self.ctx
                        .git(repo)
                        .sub("rm")
                        .flag("-f")
                        .flag("-r")
                        .flag("-q")
                        .flag("--ignore-unmatch")
                        .pathspecs(paths),
                    opts,
                    &[],
                )
                .await;
        }
        self.ctx
            .exec(
                self.ctx
                    .git(repo)
                    .sub("restore")
                    .opt("--source", "HEAD")
                    .flag("--staged")
                    .flag("--worktree")
                    .pathspecs(paths),
                opts,
                &[],
            )
            .await
    }

    /// `git clean -f [-d] [-x] [-n] [-- paths]`; returns the paths git reported.
    async fn clean_impl(
        &self,
        repo: &RepositoryInfo,
        paths: Option<&[Pathspec]>,
        clean: &CleanOptions,
        opts: &CallOptions,
    ) -> Result<Vec<RepoRelativePath>> {
        if paths.is_some_and(<[Pathspec]>::is_empty) {
            return Ok(Vec::new());
        }
        let mut b = self.ctx.git(repo).sub("clean");
        b = if clean.dry_run {
            b.flag("-n")
        } else {
            b.flag("-f")
        };
        if clean.directories {
            b = b.flag("-d");
        }
        if clean.ignored {
            b = b.flag("-x");
        }
        if let Some(p) = paths {
            b = b.pathspecs(p);
        }
        let out = self.ctx.run(b, opts, &[]).await?;
        Ok(parse_clean_output(&out.stdout))
    }

    /// `git restore --source=<rev> [--staged] [--worktree] -- paths`.
    async fn restore_impl(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        paths: &[Pathspec],
        sides: &PathSides,
        opts: &CallOptions,
    ) -> Result<()> {
        if !sides.staged && !sides.worktree {
            return Err(invalid_argument(
                "error.write.restoreSides",
                "Choose the staged side, the worktree or both.",
                &[],
            ));
        }
        if paths.is_empty() {
            return Ok(());
        }
        let mut b = self
            .ctx
            .git(repo)
            .sub("restore")
            .opt("--source", rev.as_str());
        if sides.staged {
            b = b.flag("--staged");
        }
        if sides.worktree {
            b = b.flag("--worktree");
        }
        self.ctx.exec(b.pathspecs(paths), opts, &[]).await
    }

    /// `git rm --cached -r -q -- paths`.
    async fn remove_from_index_impl(
        &self,
        repo: &RepositoryInfo,
        paths: &[Pathspec],
        opts: &CallOptions,
    ) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        self.ctx
            .exec(
                self.ctx
                    .git(repo)
                    .sub("rm")
                    .flag("--cached")
                    .flag("-r")
                    .flag("-q")
                    .pathspecs(paths),
                opts,
                &[],
            )
            .await
    }
}

impl WorkingTreePort for WorkingTreeCli {
    fn stage<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a PathSelection,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.stage_impl(repo, paths, opts))
    }

    fn unstage<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a PathSelection,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.unstage_impl(repo, paths, opts))
    }

    fn apply_patch<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        patch: &'a str,
        apply: &'a ApplyPatchOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.apply_patch_impl(repo, patch, apply, opts))
    }

    fn discard<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [Pathspec],
        sides: &'a PathSides,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.discard_impl(repo, paths, sides, opts))
    }

    fn clean<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: Option<&'a [Pathspec]>,
        clean: &'a CleanOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RepoRelativePath>>> {
        Box::pin(self.clean_impl(repo, paths, clean, opts))
    }

    fn restore<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        paths: &'a [Pathspec],
        sides: &'a PathSides,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.restore_impl(repo, rev, paths, sides, opts))
    }

    fn remove_from_index<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [Pathspec],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.remove_from_index_impl(repo, paths, opts))
    }
}
