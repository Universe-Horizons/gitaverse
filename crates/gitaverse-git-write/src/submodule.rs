//! `SubmoduleCli`: list, add, init, update, deinit and a complete removal flow (F-067). Port of
//! `write/submodule.ts`.

use std::path::Path;
use std::sync::{Arc, LazyLock};

use gitaverse_domain::{RepoRelativePath, RepositoryInfo, Submodule, SubmoduleState};
use gitaverse_git_parsers::SubmoduleStatusParser;
use gitaverse_kernel::{BoxFuture, CallOptions, DetailValue, ErrorCode, MessageParam, Result};
use gitaverse_ports::{
    Pathspec, RemoveOptions, SubmoduleAddOptions, SubmoduleDeinitOptions, SubmodulePort,
    SubmoduleUpdateOptions,
};

use crate::internal::{
    Refinement, WriteContext, aborted, engine_error, invalid_argument, stderr_of,
};

static SUBMODULE_RULES: LazyLock<[Refinement; 3]> = LazyLock::new(|| {
    [
        Refinement::new(
            "error.git.submoduleExists",
            r"^fatal: '[^']*' already exists in the index",
            true,
            ErrorCode::PreconditionFailed,
            "A submodule or file already exists at that path.",
        )
        .reason("alreadyExists"),
        Refinement::new(
            "error.git.submoduleCloneFailed",
            r"^fatal: clone of '[^']*' into submodule path '[^']*' failed",
            true,
            ErrorCode::Io,
            "The submodule could not be cloned.",
        ),
        Refinement::new(
            "error.git.submoduleNoPathspecMatch",
            r"^error: pathspec '[^']*' did not match any file\(s\) known to git",
            true,
            ErrorCode::NotFound,
            "No submodule at that path.",
        ),
    ]
});

/// `submodule.<name>.*` keys: `<name>` must not let the key escape the section.
fn is_safe_submodule_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('\0') && !name.contains(['\r', '\n'])
}

fn specs_of(paths: &[RepoRelativePath]) -> Vec<Pathspec> {
    paths.iter().map(|p| Pathspec::new(p.as_str())).collect()
}

/// Git CLI implementation of [`SubmodulePort`].
#[derive(Debug, Clone)]
pub(crate) struct SubmoduleCli {
    ctx: Arc<WriteContext>,
}

impl SubmoduleCli {
    pub(crate) fn new(ctx: Arc<WriteContext>) -> Self {
        Self { ctx }
    }

    /// `git submodule status` joined with `git config -z --file .gitmodules --list` (names and
    /// URLs). Empty for a bare repository or without `.gitmodules`.
    async fn list_impl(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<Vec<Submodule>> {
        let Some(worktree) = &repo.worktree else {
            return Ok(Vec::new());
        };
        let status = self
            .ctx
            .run(self.ctx.git(repo).sub("submodule status"), opts, &[])
            .await?;
        let gitmodules = self.ctx.path().join(&[worktree.as_str(), ".gitmodules"]);
        if !self.ctx.fs().exists(Path::new(&gitmodules), opts).await {
            return SubmoduleStatusParser::new().parse_all(&status.stdout, &[]);
        }
        let config = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("config")
                    .flag("-z")
                    .opt("--file", ".gitmodules")
                    .flag("--list")
                    // 1: the file is missing or empty.
                    .expect_exit(&[0, 1]),
                opts,
                &[],
            )
            .await?;
        let declared: &[u8] = if config.exit_code == 0 {
            &config.stdout
        } else {
            &[]
        };
        SubmoduleStatusParser::new().parse_all(&status.stdout, declared)
    }

    async fn find(
        &self,
        repo: &RepositoryInfo,
        path: &RepoRelativePath,
        opts: &CallOptions,
    ) -> Result<Submodule> {
        let all = self.list_impl(repo, opts).await?;
        all.into_iter().find(|s| &s.path == path).ok_or_else(|| {
            engine_error(
                ErrorCode::NotFound,
                "error.write.submoduleMissing",
                "No submodule at {path}.",
                vec![("path", DetailValue::from(path.as_str()))],
                &[("path", MessageParam::from(path.as_str()))],
            )
        })
    }

    /// `git submodule add [-b <branch>] [--name <name>] -- <url> <path>`.
    async fn add_impl(
        &self,
        repo: &RepositoryInfo,
        add: &SubmoduleAddOptions,
        opts: &CallOptions,
    ) -> Result<Submodule> {
        if add.url.is_empty() || add.url.starts_with('-') {
            return Err(invalid_argument(
                "error.write.submoduleUrl",
                "A submodule URL must not be empty or start with \"-\".",
                &[],
            ));
        }
        if add
            .name
            .as_deref()
            .is_some_and(|n| !is_safe_submodule_name(n))
        {
            return Err(invalid_argument(
                "error.write.submoduleName",
                "Invalid submodule name.",
                &[],
            ));
        }
        if add.branch.as_deref().is_some_and(|b| b.starts_with('-')) {
            return Err(invalid_argument(
                "error.write.submoduleBranch",
                "A branch must not start with \"-\".",
                &[],
            ));
        }
        let mut b = self.ctx.git(repo).sub("submodule add").flag("--quiet");
        if let Some(branch) = &add.branch {
            b = b.opt("-b", branch);
        }
        // git-submodule.sh accepts `--name <name>`, not `--name=<name>`; a name starting with
        // `-` is refused by the builder (no --end-of-options for submodule).
        if let Some(name) = &add.name {
            b = b.flag("--name").arg(name);
        }
        // `submodule add` takes no --end-of-options; `--` ends its options, so the URL and path
        // go after it (rendered verbatim: literal pathspecs).
        b = b.pathspecs(&[
            Pathspec::new(add.url.as_str()),
            Pathspec::new(add.path.as_str()),
        ]);
        self.ctx.exec(b, opts, &*SUBMODULE_RULES).await?;
        self.find(repo, &add.path, opts).await
    }

    /// `git submodule init [-- paths]`.
    async fn init_impl(
        &self,
        repo: &RepositoryInfo,
        paths: Option<&[RepoRelativePath]>,
        opts: &CallOptions,
    ) -> Result<()> {
        let mut b = self.ctx.git(repo).sub("submodule init").flag("--quiet");
        if let Some(p) = paths.filter(|p| !p.is_empty()) {
            b = b.pathspecs(&specs_of(p));
        }
        self.ctx.exec(b, opts, &*SUBMODULE_RULES).await
    }

    /// `git submodule update [--init] [--recursive] [-- paths]` (no default deadline: clones).
    async fn update_impl(
        &self,
        repo: &RepositoryInfo,
        update: &SubmoduleUpdateOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        let mut b = self
            .ctx
            .git(repo)
            .sub("submodule update")
            .flag("--quiet")
            .no_timeout();
        if update.init {
            b = b.flag("--init");
        }
        if update.recursive {
            b = b.flag("--recursive");
        }
        if !update.paths.is_empty() {
            b = b.pathspecs(&specs_of(&update.paths));
        }
        self.ctx.exec(b, opts, &*SUBMODULE_RULES).await
    }

    /// `git submodule deinit [-f] -- <path>`.
    async fn deinit_impl(
        &self,
        repo: &RepositoryInfo,
        path: &RepoRelativePath,
        deinit: &SubmoduleDeinitOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        let mut b = self.ctx.git(repo).sub("submodule deinit").flag("--quiet");
        if deinit.force {
            b = b.flag("-f");
        }
        self.ctx
            .exec(
                b.pathspecs(&[Pathspec::new(path.as_str())]),
                opts,
                &*SUBMODULE_RULES,
            )
            .await
    }

    /// Removal flow: `submodule deinit -f`, `git rm -f` (drops the gitlink and the
    /// `.gitmodules` section, staged), `config --remove-section submodule.<name>` when still
    /// present, and the module's git directory under `<common dir>/modules/<name>`.
    async fn remove_impl(
        &self,
        repo: &RepositoryInfo,
        path: &RepoRelativePath,
        opts: &CallOptions,
    ) -> Result<()> {
        let sub = self.find(repo, path, opts).await?;
        let name = sub.name;
        if !matches!(
            sub.state,
            SubmoduleState::Uninitialized | SubmoduleState::Missing
        ) {
            self.deinit_impl(repo, path, &SubmoduleDeinitOptions { force: true }, opts)
                .await?;
        }
        if let Some(stop) = aborted(opts) {
            return Err(stop);
        }
        self.ctx
            .exec(
                self.ctx
                    .git(repo)
                    .sub("rm")
                    .flag("-f")
                    .flag("-q")
                    .flag("--ignore-unmatch")
                    .pathspecs(&[Pathspec::new(path.as_str())]),
                opts,
                &*SUBMODULE_RULES,
            )
            .await?;
        let section = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("config")
                    .flag("--local")
                    .flag("--remove-section")
                    .arg(&format!("submodule.{name}")),
                opts,
                &[],
            )
            .await;
        if let Err(e) = section
            && !stderr_of(&e).contains("no such section")
        {
            return Err(e);
        }
        if !is_safe_submodule_name(&name) || name.split(['\\', '/']).any(|s| s == "..") {
            tracing::warn!(name = %name, "submodule.remove.unsafeModuleDir");
            return Ok(());
        }
        let p = self.ctx.path();
        let modules = p.join(&[repo.common_dir.as_str(), "modules"]);
        let mut parts: Vec<&str> = vec![&modules];
        parts.extend(name.split('/'));
        let dir = p.join(&parts);
        if !dir.starts_with(&format!("{modules}{}", p.sep())) {
            return Ok(());
        }
        self.ctx
            .fs()
            .remove(Path::new(&dir), &RemoveOptions { recursive: true }, opts)
            .await
    }
}

impl SubmodulePort for SubmoduleCli {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Submodule>>> {
        Box::pin(self.list_impl(repo, opts))
    }

    fn add<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        add: &'a SubmoduleAddOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Submodule>> {
        Box::pin(self.add_impl(repo, add, opts))
    }

    fn init<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: Option<&'a [RepoRelativePath]>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.init_impl(repo, paths, opts))
    }

    fn update<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        update: &'a SubmoduleUpdateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.update_impl(repo, update, opts))
    }

    fn deinit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        deinit: &'a SubmoduleDeinitOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.deinit_impl(repo, path, deinit, opts))
    }

    fn remove<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.remove_impl(repo, path, opts))
    }
}
