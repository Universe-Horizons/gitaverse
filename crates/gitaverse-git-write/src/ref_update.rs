//! `RefUpdateCli`: compare-and-swap ref updates with reflog, symbolic refs and the object
//! plumbing used for undo snapshots and the temporary-index backup (F-064). Port of
//! `write/ref-update.ts`.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use gitaverse_domain::{Oid, RefName, RepositoryInfo, Revspec, TreeEntry, TreeEntryType};
use gitaverse_git_exec::GitCommandBuilder;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, MessageParam, Result};
use gitaverse_ports::{
    ExpectedOld, ReadTreeOptions, RefUpdatePort, UpdatableRef, WriteTreeOptions,
};

use crate::internal::{Refinement, WriteContext, invalid_argument, oid_from_output, oid_rev};

static CAS_RULES: LazyLock<[Refinement; 1]> = LazyLock::new(|| {
    [Refinement::new(
        "error.git.casMissing",
        r"cannot lock ref '[^']*': unable to resolve reference",
        false,
        ErrorCode::PreconditionFailed,
        "A reference changed since it was read.",
    )
    .reason("refChanged")]
});

fn tree_modes(t: TreeEntryType) -> &'static [&'static str] {
    match t {
        TreeEntryType::Blob => &["100644", "100755", "120000"],
        TreeEntryType::Tree => &["040000", "40000"],
        TreeEntryType::Commit => &["160000"],
    }
}

fn type_name(t: TreeEntryType) -> &'static str {
    match t {
        TreeEntryType::Blob => "blob",
        TreeEntryType::Tree => "tree",
        TreeEntryType::Commit => "commit",
    }
}

/// Reflog messages (and stash messages) are one line: git would fold the rest anyway.
pub(crate) fn one_line(reason: &str) -> String {
    reason
        .split(['\r', '\n'])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_owned()
}

/// A native absolute path for `GIT_INDEX_FILE` (git would resolve a relative one per cwd).
fn check_index_file(ctx: &WriteContext, index_file: Option<&Path>) -> Result<Option<String>> {
    let Some(path) = index_file else {
        return Ok(None);
    };
    match path.to_str() {
        Some(s) if !s.contains('\0') && ctx.path().is_absolute(s) => Ok(Some(s.to_owned())),
        _ => Err(invalid_argument(
            "error.write.indexFile",
            "An index file must be an absolute path.",
            &[],
        )),
    }
}

fn with_index(b: GitCommandBuilder, index_file: Option<&str>) -> GitCommandBuilder {
    // GIT_INDEX_FILE is never inherited; it is set explicitly only for the backup index.
    match index_file {
        Some(f) => b.env(&[("GIT_INDEX_FILE", f)]),
        None => b,
    }
}

/// Git CLI implementation of [`RefUpdatePort`].
#[derive(Debug, Clone)]
pub(crate) struct RefUpdateCli {
    ctx: Arc<WriteContext>,
}

impl RefUpdateCli {
    pub(crate) fn new(ctx: Arc<WriteContext>) -> Self {
        Self { ctx }
    }

    /// `git update-ref --create-reflog -m <reason> <ref> <new> [<old>]`;
    /// `ExpectedOld::MustNotExist` passes the null id of the repository's object format (the
    /// ref must not exist).
    async fn update_impl(
        &self,
        repo: &RepositoryInfo,
        name: &UpdatableRef,
        new_oid: &Oid,
        expected_old: &ExpectedOld,
        reason: &str,
        opts: &CallOptions,
    ) -> Result<()> {
        let message = one_line(reason);
        if message.is_empty() {
            return Err(invalid_argument(
                "error.write.reflogReason",
                "A reflog reason is required.",
                &[],
            ));
        }
        let mut b = self
            .ctx
            .git(repo)
            .sub("update-ref")
            .flag("--create-reflog")
            .opt("-m", &message)
            .arg(name.as_str())
            .rev(&oid_rev(new_oid));
        match expected_old {
            ExpectedOld::Unconditional => {}
            ExpectedOld::MustNotExist => b = b.rev(&oid_rev(&Oid::null(repo.object_format))),
            ExpectedOld::Oid(old) => b = b.rev(&oid_rev(old)),
        }
        self.ctx.exec(b, opts, &*CAS_RULES).await
    }

    /// `git update-ref --no-deref -d <ref> [<old>]`; deleting a missing ref without
    /// `expected_old` succeeds. A symbolic ref is deleted itself, never its target (`<old>` is
    /// compared with the value it resolves to).
    async fn delete_impl(
        &self,
        repo: &RepositoryInfo,
        name: &RefName,
        expected_old: Option<&Oid>,
        opts: &CallOptions,
    ) -> Result<()> {
        let mut b = self
            .ctx
            .git(repo)
            .sub("update-ref")
            .flag("--no-deref")
            .flag("-d")
            .arg(name.as_str());
        if let Some(old) = expected_old {
            b = b.rev(&oid_rev(old));
        }
        self.ctx.exec(b, opts, &*CAS_RULES).await
    }

    /// `git symbolic-ref -m <reason> <ref> <target>`.
    async fn symbolic_update_impl(
        &self,
        repo: &RepositoryInfo,
        name: &UpdatableRef,
        target: &RefName,
        opts: &CallOptions,
    ) -> Result<()> {
        self.ctx
            .exec(
                self.ctx
                    .git(repo)
                    .sub("symbolic-ref")
                    .opt("-m", "gitaverse: symbolic-ref")
                    .arg(name.as_str())
                    .ref_name(target),
                opts,
                &[],
            )
            .await
    }

    /// `git write-tree` (with `GIT_INDEX_FILE=<index_file>` when given).
    pub(crate) async fn write_tree_impl(
        &self,
        repo: &RepositoryInfo,
        write: &WriteTreeOptions,
        opts: &CallOptions,
    ) -> Result<Oid> {
        let index_file = check_index_file(&self.ctx, write.index_file.as_deref())?;
        let out = self
            .ctx
            .run(
                with_index(self.ctx.git(repo).sub("write-tree"), index_file.as_deref()),
                opts,
                &[],
            )
            .await?;
        oid_from_output(&out, "write-tree")
    }

    /// `git read-tree [--reset] <treeish>` (with `GIT_INDEX_FILE` when given).
    pub(crate) async fn read_tree_impl(
        &self,
        repo: &RepositoryInfo,
        treeish: &Revspec,
        read: &ReadTreeOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        let index_file = check_index_file(&self.ctx, read.index_file.as_deref())?;
        let mut b = self.ctx.git(repo).sub("read-tree");
        if read.reset {
            b = b.flag("--reset");
        }
        b = b.rev(treeish);
        self.ctx
            .exec(with_index(b, index_file.as_deref()), opts, &[])
            .await
    }

    /// `git commit-tree --no-gpg-sign [-p <parent>]... -F - <tree>`: plumbing commits
    /// (snapshots) are never signed, so they never prompt for a passphrase.
    pub(crate) async fn commit_tree_impl(
        &self,
        repo: &RepositoryInfo,
        tree: &Oid,
        parents: &[Oid],
        message: &str,
        opts: &CallOptions,
    ) -> Result<Oid> {
        if message.contains('\0') {
            return Err(invalid_argument(
                "error.write.commitMessageNul",
                "A commit message must not contain NUL.",
                &[],
            ));
        }
        let mut b = self.ctx.git(repo).sub("commit-tree").flag("--no-gpg-sign");
        for p in parents {
            b = b.opt("-p", p.as_str());
        }
        b = b.opt("-F", "-").stdin(message).rev(&oid_rev(tree));
        let out = self.ctx.run(b, opts, &[]).await?;
        oid_from_output(&out, "commit-tree")
    }

    /// `git mktree -z` with `<mode> <type> <oid>\t<name>` records on stdin.
    async fn mktree_impl(
        &self,
        repo: &RepositoryInfo,
        entries: &[TreeEntry],
        opts: &CallOptions,
    ) -> Result<Oid> {
        let mut records = String::new();
        for e in entries {
            let path = e.path.as_str();
            if path.contains('/') || path.is_empty() || path.contains('\0') {
                return Err(invalid_argument(
                    "error.write.mktreePath",
                    "A tree entry name must be a single component.",
                    &[],
                ));
            }
            if !tree_modes(e.entry_type).contains(&e.mode.as_str()) {
                return Err(invalid_argument(
                    "error.write.mktreeMode",
                    "Mode {mode} does not fit a {type} entry.",
                    &[
                        ("mode", MessageParam::from(e.mode.as_str())),
                        ("type", MessageParam::from(type_name(e.entry_type))),
                    ],
                ));
            }
            let _ = write!(
                records,
                "{} {} {}\t{}\0",
                e.mode,
                type_name(e.entry_type),
                e.oid,
                path
            );
        }
        let out = self
            .ctx
            .run(
                self.ctx.git(repo).sub("mktree").flag("-z").stdin(records),
                opts,
                &[],
            )
            .await?;
        oid_from_output(&out, "mktree")
    }

    /// `git hash-object -w --stdin` (no filters: the bytes are stored as given).
    async fn hash_object_impl(
        &self,
        repo: &RepositoryInfo,
        data: &[u8],
        opts: &CallOptions,
    ) -> Result<Oid> {
        let out = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("hash-object")
                    .flag("-w")
                    .flag("--stdin")
                    .stdin(data.to_vec()),
                opts,
                &[],
            )
            .await?;
        oid_from_output(&out, "hash-object")
    }

    /// `git update-index -q --refresh` (exit 1 for files needing an update is not an error).
    async fn update_index_refresh_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<()> {
        if repo.worktree.is_none() {
            return Ok(());
        }
        self.ctx
            .exec(
                self.ctx
                    .git(repo)
                    .sub("update-index")
                    .flag("-q")
                    .flag("--refresh")
                    .expect_exit(&[0, 1]),
                opts,
                &[],
            )
            .await
    }
}

impl RefUpdatePort for RefUpdateCli {
    fn update<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a UpdatableRef,
        new_oid: &'a Oid,
        expected_old: &'a ExpectedOld,
        reason: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.update_impl(repo, name, new_oid, expected_old, reason, opts))
    }

    fn delete<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a RefName,
        expected_old: Option<&'a Oid>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.delete_impl(repo, name, expected_old, opts))
    }

    fn symbolic_update<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a UpdatableRef,
        target: &'a RefName,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.symbolic_update_impl(repo, name, target, opts))
    }

    fn write_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        write: &'a WriteTreeOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        Box::pin(self.write_tree_impl(repo, write, opts))
    }

    fn read_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        treeish: &'a Revspec,
        read: &'a ReadTreeOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.read_tree_impl(repo, treeish, read, opts))
    }

    fn commit_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        tree: &'a Oid,
        parents: &'a [Oid],
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        Box::pin(self.commit_tree_impl(repo, tree, parents, message, opts))
    }

    fn mktree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        entries: &'a [TreeEntry],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        Box::pin(self.mktree_impl(repo, entries, opts))
    }

    fn hash_object<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        Box::pin(self.hash_object_impl(repo, data, opts))
    }

    fn update_index_refresh<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.update_index_refresh_impl(repo, opts))
    }
}
