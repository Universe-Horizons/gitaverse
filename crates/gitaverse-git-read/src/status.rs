//! `StatusCli`: [`StatusPort`] over `git status --porcelain=v2 -z` plus the operation-state
//! files, and the ignored directories over `git status --ignored=matching`. Port of
//! `read/status.ts`.

use std::sync::Arc;

use futures_lite::future::zip;
use gitaverse_domain::{RepositoryInfo, UntrackedMode, WorkingTreeStatus};
use gitaverse_git_parsers::{StatusV2Options, StatusV2Parser};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{StatusOptions, StatusPort};

use crate::internal::{ReadContext, aborted_result, decode_text, lines, read_command, run_git};
use crate::op_state::read_operation_state;
use crate::read_engine_error;

fn untracked_flag(mode: UntrackedMode) -> &'static str {
    match mode {
        UntrackedMode::All => "--untracked-files=all",
        UntrackedMode::Normal => "--untracked-files=normal",
        UntrackedMode::No => "--untracked-files=no",
    }
}

/// Working-tree status.
///
/// `git status --porcelain=v2 -z --branch --show-stash --renames --untracked-files=<mode>
/// [--ignored] -- [pathspecs]`, run read-only (`GIT_OPTIONAL_LOCKS=0`, so a held `index.lock`
/// does not block it; the executor still retries a read once on `IndexLocked`). The operation
/// state is read concurrently from the git directory. A remote-tracking upstream is confirmed
/// against `git remote` only when one is reported (the porcelain format prints short names).
///
/// Errors: `Unsupported` for a bare repository. (TypeScript's `InvalidArgument` for an unknown
/// untracked mode cannot happen: the mode is an enum.)
pub(crate) struct StatusCli {
    ctx: Arc<ReadContext>,
}

impl StatusCli {
    pub(crate) fn new(ctx: Arc<ReadContext>) -> Self {
        Self { ctx }
    }

    async fn status_impl(
        &self,
        repo: &RepositoryInfo,
        status: &StatusOptions,
        opts: &CallOptions,
    ) -> Result<WorkingTreeStatus> {
        aborted_result(opts)?;
        if repo.is_bare || repo.worktree.is_none() {
            return Err(read_engine_error!(
                ErrorCode::Unsupported,
                "status.bare",
                "A bare repository has no working tree status."
            ));
        }
        let mut b = read_command(&self.ctx, Some(repo))
            .sub("status")
            .flag("--porcelain=v2")
            .flag("-z")
            .flag("--branch")
            .flag("--show-stash")
            .flag("--renames")
            .flag(untracked_flag(status.untracked));
        if status.ignored {
            b = b.flag("--ignored");
        }
        b = b.pathspecs(&status.paths);
        let (run, operation) = zip(
            run_git(&self.ctx, &b, opts),
            read_operation_state(&self.ctx.fs, repo, opts),
        )
        .await;
        let run = run?;
        let operation = operation?;
        let mut parsed = StatusV2Parser::new()
            .parse_all(&run.stdout, &StatusV2Options::new(status.untracked))?;
        if parsed
            .upstream
            .as_ref()
            .is_some_and(|u| u.ref_name.as_str().starts_with("refs/remotes/"))
        {
            // Without remote names a local upstream such as `feature/x` would read as
            // remote-tracking.
            let remotes = run_git(
                &self.ctx,
                &read_command(&self.ctx, Some(repo)).sub("remote"),
                opts,
            )
            .await?;
            let names: Vec<String> = lines(&decode_text(&remotes.stdout))
                .into_iter()
                .map(str::to_owned)
                .collect();
            let mut with_remotes = StatusV2Options::new(status.untracked);
            with_remotes.remotes = Some(names);
            parsed = StatusV2Parser::new().parse_all(&run.stdout, &with_remotes)?;
        }
        Ok(parsed.into_working_tree_status(operation))
    }

    async fn ignored_directories_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<Vec<String>> {
        aborted_result(opts)?;
        if repo.is_bare || repo.worktree.is_none() {
            return Err(read_engine_error!(
                ErrorCode::Unsupported,
                "status.bare",
                "A bare repository has no working tree status."
            ));
        }
        // `--ignored=matching` reports a directory only when an ignore pattern matches it (so
        // every file that appears below it later is ignored too), and does not walk into it.
        // `ls-files --others --ignored --directory` would also report untracked directories
        // that merely hold nothing but ignored files, where a new file is not ignored.
        let b = read_command(&self.ctx, Some(repo))
            .sub("status")
            .flag("--porcelain=v1")
            .flag("-z")
            .flag("--ignored=matching")
            .flag("--untracked-files=normal")
            .flag("--no-renames")
            .flag("--ignore-submodules=all");
        let run = run_git(&self.ctx, &b, opts).await?;
        Ok(run
            .stdout
            .split(|b| *b == 0)
            .filter_map(|entry| entry.strip_prefix(b"!! "))
            .filter(|path| path.last() == Some(&b'/'))
            .map(decode_text)
            .collect())
    }
}

impl StatusPort for StatusCli {
    fn status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        Box::pin(self.status_impl(repo, status, opts))
    }

    fn ignored_directories<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(self.ignored_directories_impl(repo, opts))
    }
}
