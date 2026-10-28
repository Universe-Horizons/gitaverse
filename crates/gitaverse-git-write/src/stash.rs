//! `StashCli`: stash push/apply/pop/drop, single-path apply, order-preserving rename and the
//! `create`/`store` plumbing (F-058, F-059, F-060). Port of `write/stash.ts`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};

use gitaverse_domain::{Oid, RepoRelativePath, RepositoryInfo, Revspec, StashRef};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, DetailValue, ErrorCode, Message, MessageParam, Result,
};
use gitaverse_ports::{
    Pathspec, PathspecMagic, ReadTreeOptions, RemoveOptions, StashApplyOptions,
    StashApplyPathsOptions, StashPort, StashPushOptions, WriteTreeOptions,
};

use crate::internal::{
    Refinement, WriteContext, aborted, engine_error, head_rev, invalid_argument, oid_from_output,
    oid_rev, recode, stash_selector, stderr_of, text, without_signal,
};
use crate::ref_update::{RefUpdateCli, one_line};

static STASH_RULES: LazyLock<[Refinement; 3]> = LazyLock::new(|| {
    [
        Refinement::new(
            "error.git.stashMissing",
            r"is not a valid reference|^fatal: log for 'stash' only has \d+ entries",
            true,
            ErrorCode::NotFound,
            "The stash entry does not exist.",
        )
        .from_codes(&[ErrorCode::UnknownRevision, ErrorCode::GitFailed]),
        Refinement::new(
            "error.git.stashIndexConflicts",
            r"^Conflicts in index\. Try without --index\.",
            true,
            ErrorCode::Conflict,
            "The stashed index does not apply cleanly.",
        ),
        Refinement::new(
            "error.git.stashUnborn",
            r"You do not have the initial commit yet",
            false,
            ErrorCode::PreconditionFailed,
            "The current branch has no commits yet.",
        )
        .reason("unbornBranch"),
    ]
});

/// Every path of the repository, as a magic pathspec (see `StashCli::push_impl`).
fn whole_tree() -> [Pathspec; 1] {
    [Pathspec::with_magic("*", PathspecMagic::Top)]
}

/// One record of `git diff-index --raw -z --no-renames`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawChange {
    pub(crate) new_mode: String,
    pub(crate) new_oid: String,
    pub(crate) path: String,
}

/// Parses `:<old mode> <new mode> <old oid> <new oid> <status>\0<path>\0` records.
pub(crate) fn parse_raw_changes(bytes: &[u8]) -> Result<Vec<RawChange>> {
    let all = text(bytes);
    let mut tokens: Vec<&str> = all.split('\0').collect();
    if tokens.last() == Some(&"") {
        tokens.pop();
    }
    let mut out = Vec::new();
    for pair in tokens.chunks(2) {
        let header = pair.first().copied().unwrap_or("");
        let path = pair.get(1);
        let fields: Vec<&str> = header
            .strip_prefix(':')
            .map(|h| h.split(' ').collect())
            .unwrap_or_default();
        let (5, Some(new_mode), Some(new_oid), Some(path)) =
            (fields.len(), fields.get(1), fields.get(3), path)
        else {
            let near: String = header.chars().take(120).collect();
            return Err(AppError::new(
                ErrorCode::ParseError,
                Message::new("error.write.diffIndex", "Unexpected git diff-index output."),
            )
            .with_detail("near", near));
        };
        out.push(RawChange {
            new_mode: (*new_mode).to_owned(),
            new_oid: (*new_oid).to_owned(),
            path: (*path).to_owned(),
        });
    }
    Ok(out)
}

/// True when `listed` (a path from ls-tree) is selected by the literal pathspec `spec`.
fn covers(spec: &Pathspec, listed: &str) -> bool {
    let Ok(p) = RepoRelativePath::parse(&spec.path) else {
        return false;
    };
    let p = p.as_str();
    listed == p
        || listed
            .strip_prefix(p)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn stash_missing(index: u32) -> AppError {
    engine_error(
        ErrorCode::NotFound,
        "error.write.stashMissing",
        "The stash entry {index} does not exist.",
        Vec::new(),
        &[("index", MessageParam::from(index))],
    )
}

fn stash_message_nul() -> AppError {
    invalid_argument(
        "error.write.stashMessageNul",
        "A stash message must not contain NUL.",
        &[],
    )
}

/// Git CLI implementation of [`StashPort`].
#[derive(Debug)]
pub(crate) struct StashCli {
    ctx: Arc<WriteContext>,
    plumbing: RefUpdateCli,
    tmp_counter: AtomicU64,
}

impl StashCli {
    pub(crate) fn new(ctx: Arc<WriteContext>, plumbing: RefUpdateCli) -> Self {
        Self {
            ctx,
            plumbing,
            tmp_counter: AtomicU64::new(0),
        }
    }

    /// `refs/stash`, or `None` when there is no stash.
    async fn stash_tip(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<Option<String>> {
        let out = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("rev-parse")
                    .flag("-q")
                    .flag("--verify")
                    .arg("refs/stash")
                    .expect_exit(&[0, 1]),
                opts,
                &[],
            )
            .await?;
        Ok((out.exit_code == 0).then(|| text(&out.stdout).trim().to_owned()))
    }

    async fn entry(
        &self,
        repo: &RepositoryInfo,
        index: u32,
        opts: &CallOptions,
    ) -> Result<StashRef> {
        let list = self.ctx.stash_list(repo, opts).await?;
        usize::try_from(index)
            .ok()
            .and_then(|i| list.into_iter().nth(i))
            .ok_or_else(|| stash_missing(index))
    }

    /// `git stash push [-m <msg>] [--include-untracked] [--keep-index] [--staged] [-- paths]`.
    ///
    /// Returns the new `stash@{0}`, or `None` when git found nothing to stash; `InvalidArgument`
    /// for `staged` together with `include_untracked` (git refuses the pair).
    async fn push_impl(
        &self,
        repo: &RepositoryInfo,
        push: &StashPushOptions,
        opts: &CallOptions,
    ) -> Result<Option<StashRef>> {
        if push.staged && push.include_untracked {
            return Err(invalid_argument(
                "error.write.stashStagedUntracked",
                "Staged-only and untracked cannot be combined.",
                &[],
            ));
        }
        let message = push.message.as_deref().map(one_line).unwrap_or_default();
        if message.contains('\0') {
            return Err(stash_message_nul());
        }
        let before = self.stash_tip(repo, opts).await?;
        // No -q: it also silences git's error messages (e.g. a held index.lock).
        let mut b = self.ctx.git(repo).sub("stash push");
        if !message.is_empty() {
            b = b.opt("-m", &message);
        }
        if push.include_untracked {
            b = b.flag("--include-untracked");
        }
        if push.keep_index {
            b = b.flag("--keep-index");
        }
        if push.staged {
            b = b.flag("--staged");
        }
        if !push.paths.is_empty() {
            b = b.pathspecs(&push.paths);
        } else if push.include_untracked || push.keep_index {
            // Without paths, these two hand `:/` to helper commands (`clean`, `checkout`),
            // which the builder's `--literal-pathspecs` turns into a literal, non-matching
            // path: `--keep-index` fails and `--include-untracked` leaves the stashed files
            // behind. `:(top)*` selects the same changes and keeps pathspec magic on. The plain
            // and `--staged` forms run no helper with a pathspec, so they keep git's native
            // (`reset --hard`) path.
            b = b.pathspecs(&whole_tree());
        }
        let r = self.ctx.exec(b, opts, &*STASH_RULES).await;
        self.ctx.explain_silent_lock(repo, r, opts).await?;
        let after = self.stash_tip(repo, opts).await?;
        if after.is_none() || after == before {
            return Ok(None);
        }
        self.entry(repo, 0, opts).await.map(Some)
    }

    async fn apply_or_pop(
        &self,
        action: &str,
        repo: &RepositoryInfo,
        index: u32,
        apply: &StashApplyOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        let mut b = self.ctx.git(repo).sub(action).flag("-q");
        if apply.reinstate_index {
            b = b.flag("--index");
        }
        let r = self
            .ctx
            .exec(b.rev(&stash_selector(index)?), opts, &*STASH_RULES)
            .await;
        let r = self.explain_silent_conflict(repo, r, opts).await;
        self.ctx.explain_silent_lock(repo, r, opts).await
    }

    /// Git 2.56's `stash apply -q`/`pop -q` reports a conflicted apply by its exit status only
    /// (older git printed `CONFLICT (...)` on stdout even with `-q`, which the classifier reads):
    /// a failure without a message that left unmerged entries in the index is `Conflict`.
    async fn explain_silent_conflict(
        &self,
        repo: &RepositoryInfo,
        r: Result<()>,
        opts: &CallOptions,
    ) -> Result<()> {
        let error = match r {
            Ok(()) => return Ok(()),
            Err(e) => e,
        };
        if error.code() != ErrorCode::GitFailed || !stderr_of(&error).trim().is_empty() {
            return Err(error);
        }
        let unmerged = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("ls-files")
                    .flag("-u")
                    .flag("-z")
                    .read_only(),
                &without_signal(opts),
                &[],
            )
            .await;
        match unmerged {
            Ok(out) if !out.stdout.is_empty() => Err(recode(
                &error,
                ErrorCode::Conflict,
                "error.git.stashConflict",
                "The stash entry did not apply cleanly; resolve the conflicts.",
                Vec::new(),
            )),
            _ => Err(error),
        }
    }

    /// `git stash drop stash@{n}`.
    async fn drop_impl(&self, repo: &RepositoryInfo, index: u32, opts: &CallOptions) -> Result<()> {
        self.ctx
            .exec(
                self.ctx
                    .git(repo)
                    .sub("stash drop")
                    .flag("-q")
                    .rev(&stash_selector(index)?),
                opts,
                &*STASH_RULES,
            )
            .await
    }

    /// `git checkout <stash> -- paths` (paths only in the untracked-files commit come from
    /// `<stash>^3`), then `git restore --staged -- paths` unless `staged`.
    async fn apply_paths_impl(
        &self,
        repo: &RepositoryInfo,
        index: u32,
        paths: &[Pathspec],
        apply: &StashApplyPathsOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let entry = self.entry(repo, index, opts).await?;
        let groups = self.partition(repo, &entry, paths, opts).await?;
        for (source, specs) in groups {
            self.ctx
                .exec(
                    self.ctx
                        .git(repo)
                        .sub("checkout")
                        .rev(&oid_rev(&source))
                        .pathspecs(&specs),
                    opts,
                    &*STASH_RULES,
                )
                .await?;
        }
        if apply.staged {
            return Ok(());
        }
        self.ctx
            .exec(
                self.ctx
                    .git(repo)
                    .sub("restore")
                    .flag("--staged")
                    .pathspecs(paths),
                opts,
                &[],
            )
            .await
    }

    /// Groups pathspecs by the stash commit that holds them: the stash commit itself, or its
    /// untracked-files parent. Magic pathspecs and stashes without untracked files are not
    /// split.
    async fn partition(
        &self,
        repo: &RepositoryInfo,
        entry: &StashRef,
        paths: &[Pathspec],
        opts: &CallOptions,
    ) -> Result<Vec<(Oid, Vec<Pathspec>)>> {
        let literal = paths
            .iter()
            .all(|p| matches!(p.magic, None | Some(PathspecMagic::Literal)));
        let untracked = match &entry.untracked_oid {
            Some(u) if literal => u,
            _ => return Ok(vec![(entry.oid.clone(), paths.to_vec())]),
        };
        let in_tracked = self.ls_tree(repo, &entry.oid, paths, opts).await?;
        let (tracked, rest): (Vec<Pathspec>, Vec<Pathspec>) = paths
            .iter()
            .cloned()
            .partition(|p| in_tracked.iter().any(|l| covers(p, l)));
        let mut groups = Vec::new();
        if !tracked.is_empty() {
            groups.push((entry.oid.clone(), tracked));
        }
        if !rest.is_empty() {
            groups.push((untracked.clone(), rest));
        }
        Ok(groups)
    }

    async fn ls_tree(
        &self,
        repo: &RepositoryInfo,
        tree: &Oid,
        paths: &[Pathspec],
        opts: &CallOptions,
    ) -> Result<Vec<String>> {
        let out = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("ls-tree")
                    .flag("-r")
                    .flag("-z")
                    .flag("--name-only")
                    .flag("--full-tree")
                    .rev(&oid_rev(tree))
                    .pathspecs(paths),
                opts,
                &[],
            )
            .await?;
        Ok(text(&out.stdout)
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect())
    }

    /// Changes the message of `stash@{index}` keeping every position (Template method): the
    /// entries above and including `index` are dropped and stored back, oldest first, with the
    /// new message for `index`. Stash commits are unchanged, so their times stay. If a store
    /// fails, the remaining entries are stored back with their old messages before returning
    /// the error.
    async fn rename_impl(
        &self,
        repo: &RepositoryInfo,
        index: u32,
        message: &str,
        opts: &CallOptions,
    ) -> Result<StashRef> {
        let line = one_line(message);
        if line.is_empty() || line.contains('\0') {
            return Err(invalid_argument(
                "error.write.stashMessage",
                "A stash message must be a non-empty line.",
                &[],
            ));
        }
        let list = self.ctx.stash_list(repo, opts).await?;
        let count = usize::try_from(index).ok().and_then(|i| i.checked_add(1));
        let top: Vec<StashRef> = match count {
            Some(n) if list.len() >= n => list.into_iter().take(n).collect(),
            _ => return Err(stash_missing(index)),
        };
        let rewritten: Vec<(Oid, String)> = top
            .iter()
            .enumerate()
            .map(|(k, e)| {
                let msg = if u32::try_from(k).ok() == Some(index) {
                    line.clone()
                } else {
                    e.message.clone()
                };
                (e.oid.clone(), msg)
            })
            .collect();
        self.reorder(repo, &top, &rewritten, opts).await?;
        // The rewrite happened: report it even if the caller gave up meanwhile.
        self.entry(repo, index, &without_signal(opts)).await
    }

    /// The template of every stash rewrite: drop `top.len()` entries from the top, then store
    /// `replacement` back from the last to the first so that `replacement[0]` ends as
    /// `stash@{0}`. Cancellation is honoured only before the first drop: once started, the
    /// rewrite completes.
    async fn reorder(
        &self,
        repo: &RepositoryInfo,
        top: &[StashRef],
        replacement: &[(Oid, String)],
        opts: &CallOptions,
    ) -> Result<()> {
        if let Some(stop) = aborted(opts) {
            return Err(stop);
        }
        // From here on the stash is half rewritten; a cancelled token must not leave it so.
        let uninterrupted = without_signal(opts);
        for k in 0..top.len() {
            if let Err(e) = self.drop_impl(repo, 0, &uninterrupted).await {
                self.restore(repo, top.get(..k).unwrap_or_default(), &uninterrupted)
                    .await;
                return Err(e);
            }
        }
        for k in (0..replacement.len()).rev() {
            let Some((oid, message)) = replacement.get(k) else {
                continue;
            };
            if let Err(e) = self.store_impl(repo, oid, message, &uninterrupted).await {
                self.restore(repo, top.get(..=k).unwrap_or_default(), &uninterrupted)
                    .await;
                return Err(e);
            }
        }
        Ok(())
    }

    /// Best effort: stores `entries` back (last first) with their original messages.
    async fn restore(&self, repo: &RepositoryInfo, entries: &[StashRef], opts: &CallOptions) {
        for e in entries.iter().rev() {
            if let Err(err) = self.store_impl(repo, &e.oid, &e.message, opts).await {
                tracing::error!(
                    oid = %e.oid,
                    code = %err.code(),
                    "stash.reorder.restoreFailed"
                );
            }
        }
    }

    /// `git stash create` for all changes; for `paths`, the same commits built with a
    /// temporary index: HEAD plus the staged changes of `paths` (index commit), plus their
    /// tracked worktree changes (worktree commit), parented like git's stash commits.
    async fn create_impl(
        &self,
        repo: &RepositoryInfo,
        paths: Option<&[Pathspec]>,
        opts: &CallOptions,
    ) -> Result<Option<Oid>> {
        let Some(paths) = paths else {
            let out = self
                .ctx
                .run(self.ctx.git(repo).sub("stash create"), opts, &*STASH_RULES)
                .await?;
            if text(&out.stdout).trim().is_empty() {
                return Ok(None);
            }
            return oid_from_output(&out, "stash create").map(Some);
        };
        if paths.is_empty() {
            return Ok(None);
        }
        let Some(head) = self.ctx.head_oid(repo, opts).await? else {
            return Err(engine_error(
                ErrorCode::PreconditionFailed,
                "error.write.stashUnborn",
                "The current branch has no commits yet.",
                vec![("reason", DetailValue::from("unbornBranch"))],
                &[],
            ));
        };
        let millis = self.ctx.deps().clock.now().as_millis();
        let n = self.tmp_counter.fetch_add(1, Ordering::Relaxed);
        let tmp = self.ctx.path().join(&[
            repo.git_dir.as_str(),
            &format!("gitaverse-stash-{millis}-{n}.index"),
        ]);
        let result = self.create_with_index(repo, &head, paths, &tmp, opts).await;
        let removed = self
            .ctx
            .fs()
            .remove(
                Path::new(&tmp),
                &RemoveOptions { recursive: false },
                &CallOptions::default(),
            )
            .await;
        if removed.is_err() {
            tracing::warn!(path = %tmp, "stash.create.tmpIndexLeft");
        }
        result
    }

    async fn create_with_index(
        &self,
        repo: &RepositoryInfo,
        head: &Oid,
        paths: &[Pathspec],
        tmp: &str,
        opts: &CallOptions,
    ) -> Result<Option<Oid>> {
        let env = [("GIT_INDEX_FILE", tmp)];
        let index_file = Some(PathBuf::from(tmp));
        self.plumbing
            .read_tree_impl(
                repo,
                &oid_rev(head),
                &ReadTreeOptions {
                    reset: false,
                    index_file: index_file.clone(),
                },
                opts,
            )
            .await?;
        let staged = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("diff-index")
                    .flag("--cached")
                    .flag("--raw")
                    .flag("-z")
                    .flag("--no-renames")
                    .rev(&oid_rev(head))
                    .pathspecs(paths),
                opts,
                &[],
            )
            .await?;
        let changes = parse_raw_changes(&staged.stdout)?;
        if !changes.is_empty() {
            // --index-info: `<mode> <oid>\t<path>`; mode 0 removes the path.
            let info = changes.iter().fold(String::new(), |mut acc, c| {
                let _ = write!(acc, "{} {}\t{}\0", c.new_mode, c.new_oid, c.path);
                acc
            });
            self.ctx
                .exec(
                    self.ctx
                        .git(repo)
                        .sub("update-index")
                        .flag("-z")
                        .flag("--index-info")
                        .env(&env)
                        .stdin(info),
                    opts,
                    &[],
                )
                .await?;
        }
        let write = WriteTreeOptions { index_file };
        let index_tree = self.plumbing.write_tree_impl(repo, &write, opts).await?;
        self.ctx
            .exec(
                self.ctx
                    .git(repo)
                    .sub("add")
                    .flag("-u")
                    .env(&env)
                    .pathspecs(paths),
                opts,
                &[],
            )
            .await?;
        let worktree_tree = self.plumbing.write_tree_impl(repo, &write, opts).await?;
        let tree_rev = Revspec::parse(&format!("{head}^{{tree}}"))?;
        let head_tree = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("rev-parse")
                    .flag("--verify")
                    .rev(&tree_rev),
                opts,
                &[],
            )
            .await?;
        let base = oid_from_output(&head_tree, "rev-parse")?;
        if index_tree == base && worktree_tree == base {
            return Ok(None);
        }
        let label = self.label(repo, opts).await?;
        let index_commit = self
            .plumbing
            .commit_tree_impl(
                repo,
                &index_tree,
                std::slice::from_ref(head),
                &format!("index on {label}\n"),
                opts,
            )
            .await?;
        self.plumbing
            .commit_tree_impl(
                repo,
                &worktree_tree,
                &[head.clone(), index_commit],
                &format!("WIP on {label}\n"),
                opts,
            )
            .await
            .map(Some)
    }

    /// `<branch>: <short oid> <subject>` as git's own stash messages.
    async fn label(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<String> {
        let branch = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("symbolic-ref")
                    .flag("-q")
                    .flag("--short")
                    .arg("HEAD")
                    .expect_exit(&[0, 1]),
                opts,
                &[],
            )
            .await?;
        let subject = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("log")
                    .flag("-1")
                    .opt("--format", "%h %s")
                    .rev(&head_rev()?),
                opts,
                &[],
            )
            .await?;
        let b = if branch.exit_code == 0 {
            text(&branch.stdout).trim().to_owned()
        } else {
            "(no branch)".to_owned()
        };
        Ok(format!("{b}: {}", text(&subject.stdout).trim()))
    }

    /// `git stash store -m <message> <oid>`: the commit becomes `stash@{0}`.
    async fn store_impl(
        &self,
        repo: &RepositoryInfo,
        oid: &Oid,
        message: &str,
        opts: &CallOptions,
    ) -> Result<()> {
        let line = one_line(message);
        if line.contains('\0') {
            return Err(stash_message_nul());
        }
        let mut b = self.ctx.git(repo).sub("stash store").flag("-q");
        if !line.is_empty() {
            b = b.opt("-m", &line);
        }
        self.ctx
            .exec(b.rev(&oid_rev(oid)), opts, &*STASH_RULES)
            .await
    }
}

impl StashPort for StashCli {
    fn push<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        push: &'a StashPushOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<StashRef>>> {
        Box::pin(self.push_impl(repo, push, opts))
    }

    fn apply<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        apply: &'a StashApplyOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.apply_or_pop("stash apply", repo, index, apply, opts))
    }

    fn pop<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        apply: &'a StashApplyOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.apply_or_pop("stash pop", repo, index, apply, opts))
    }

    fn drop<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.drop_impl(repo, index, opts))
    }

    fn apply_paths<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        paths: &'a [Pathspec],
        apply: &'a StashApplyPathsOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.apply_paths_impl(repo, index, paths, apply, opts))
    }

    fn rename<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<StashRef>> {
        Box::pin(self.rename_impl(repo, index, message, opts))
    }

    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: Option<&'a [Pathspec]>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        Box::pin(self.create_impl(repo, paths, opts))
    }

    fn store<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.store_impl(repo, oid, message, opts))
    }
}
