//! `BranchCli`: create, delete, rename, checkout and upstream of local branches (F-055, F-056).
//! Checkout policies (plain, force, merge) are a small Strategy table. Port of
//! `write/branch.ts`.

use std::sync::{Arc, LazyLock};

use gitaverse_domain::{HeadState, Ref, RepositoryInfo, Revspec};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    BranchCreateOptions, BranchDeleteOptions, BranchPort, BranchRenameOptions, CheckoutOptions,
    CheckoutTarget, UpstreamOptions,
};

use crate::internal::{Refinement, WriteContext, invalid_argument, short_name, stderr_of};

static BRANCH_RULES: LazyLock<[Refinement; 3]> = LazyLock::new(|| {
    [
        Refinement::new(
            "error.git.forceCheckedOutBranch",
            r"^fatal: cannot force update the (?:current )?branch '[^']*'",
            true,
            ErrorCode::PreconditionFailed,
            "The branch is checked out and cannot be reset.",
        )
        .reason("branchCheckedOut"),
        Refinement::new(
            "error.git.branchNotFound",
            r"^(?:error|fatal): (?:[Nn]o branch named|branch) '[^']*'(?: not found)?",
            true,
            ErrorCode::NotFound,
            "The branch does not exist.",
        ),
        Refinement::new(
            "error.git.upstreamMissing",
            r"^fatal: the requested upstream branch '[^']*' does not exist",
            true,
            ErrorCode::NotFound,
            "The upstream branch does not exist.",
        )
        .reason("upstreamMissing"),
    ]
});

static CHECKOUT_RULES: LazyLock<[Refinement; 1]> = LazyLock::new(|| {
    [Refinement::new(
        "error.git.checkoutOverwrite",
        r"^error: Your local changes to the following files would be overwritten by checkout",
        true,
        ErrorCode::WouldOverwrite,
        "Local changes would be overwritten by the checkout.",
    )]
});

/// How local changes are treated by a checkout (Strategy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckoutPolicy {
    /// Refuse when local changes conflict (`WouldOverwrite`).
    Keep,
    /// Throw local changes away.
    Force,
    /// Carry local changes over with a three-way merge.
    Merge,
}

impl CheckoutPolicy {
    fn flags(self) -> &'static [&'static str] {
        match self {
            Self::Keep => &[],
            Self::Force => &["-f"],
            Self::Merge => &["-m"],
        }
    }

    fn of(opts: &CheckoutOptions) -> Result<Self> {
        match (opts.force, opts.merge) {
            (true, true) => Err(invalid_argument(
                "error.write.checkoutPolicy",
                "Force and merge cannot be combined.",
                &[],
            )),
            (true, false) => Ok(Self::Force),
            (false, true) => Ok(Self::Merge),
            (false, false) => Ok(Self::Keep),
        }
    }
}

/// Git CLI implementation of [`BranchPort`].
#[derive(Debug, Clone)]
pub(crate) struct BranchCli {
    ctx: Arc<WriteContext>,
}

impl BranchCli {
    pub(crate) fn new(ctx: Arc<WriteContext>) -> Self {
        Self { ctx }
    }

    /// `git branch [-f] [--track|--no-track] <name> [<start>]` (then checkout when asked).
    async fn create_impl(
        &self,
        repo: &RepositoryInfo,
        create: &BranchCreateOptions,
        opts: &CallOptions,
    ) -> Result<Ref> {
        let name = short_name(&create.name, "refs/heads/")?;
        let mut b = self.ctx.git(repo).sub("branch");
        if create.force {
            b = b.flag("-f");
        }
        match create.track {
            Some(true) => b = b.flag("--track"),
            Some(false) => b = b.flag("--no-track"),
            None => {}
        }
        b = b.arg(&name);
        if let Some(start) = &create.start_point {
            b = b.rev(start);
        }
        self.ctx.exec(b, opts, &*BRANCH_RULES).await?;
        if create.checkout {
            self.ctx
                .exec(
                    self.ctx
                        .git(repo)
                        .sub("checkout")
                        .flag("-q")
                        .arg(&name)
                        .pathspecs(&[]),
                    opts,
                    &*CHECKOUT_RULES,
                )
                .await?;
        }
        self.ctx.read_ref(repo, &create.name, opts).await
    }

    /// `git branch -d|-D <name>`.
    async fn delete_impl(
        &self,
        repo: &RepositoryInfo,
        delete: &BranchDeleteOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        let name = short_name(&delete.name, "refs/heads/")?;
        self.ctx
            .exec(
                self.ctx
                    .git(repo)
                    .sub("branch")
                    .flag(if delete.force { "-D" } else { "-d" })
                    .arg(&name),
                opts,
                &*BRANCH_RULES,
            )
            .await
    }

    /// `git branch -m|-M <from> <to>`.
    async fn rename_impl(
        &self,
        repo: &RepositoryInfo,
        rename: &BranchRenameOptions,
        opts: &CallOptions,
    ) -> Result<Ref> {
        let from = short_name(&rename.from, "refs/heads/")?;
        let to = short_name(&rename.to, "refs/heads/")?;
        self.ctx
            .exec(
                self.ctx
                    .git(repo)
                    .sub("branch")
                    .flag(if rename.force { "-M" } else { "-m" })
                    .arg(&from)
                    .arg(&to),
                opts,
                &*BRANCH_RULES,
            )
            .await?;
        self.ctx.read_ref(repo, &rename.to, opts).await
    }

    /// `git checkout -q [-f|-m] [--detach] [-b <new>] <target> --`. A full branch name
    /// (`refs/heads/x`) is checked out by its short name so HEAD attaches to it; any other
    /// target detaches (unless `create_branch`).
    async fn checkout_impl(
        &self,
        repo: &RepositoryInfo,
        checkout: &CheckoutOptions,
        opts: &CallOptions,
    ) -> Result<HeadState> {
        let policy = CheckoutPolicy::of(checkout)?;
        if checkout.detach && checkout.create_branch.is_some() {
            return Err(invalid_argument(
                "error.write.checkoutDetachCreate",
                "Detach and create cannot be combined.",
                &[],
            ));
        }
        let mut b = self.ctx.git(repo).sub("checkout").flag("-q");
        for f in policy.flags() {
            b = b.flag(f);
        }
        if checkout.detach {
            b = b.flag("--detach");
        }
        if let Some(created) = &checkout.create_branch {
            b = b.opt("-b", &short_name(created, "refs/heads/")?);
        }
        let target = match &checkout.target {
            CheckoutTarget::Rev(r) => r.as_str(),
            CheckoutTarget::Ref(r) => r.as_str(),
        };
        let branch = (!checkout.detach && checkout.create_branch.is_none())
            .then(|| target.strip_prefix("refs/heads/"))
            .flatten()
            .filter(|short| !short.is_empty());
        b = match branch {
            Some(short) => b.arg(short),
            None => b.rev(&Revspec::parse(target)?),
        };
        self.ctx
            .exec(b.pathspecs(&[]), opts, &*CHECKOUT_RULES)
            .await?;
        self.ctx.read_head(repo, opts).await
    }

    /// `git branch --set-upstream-to=<upstream> <branch>` or `--unset-upstream` (idempotent).
    async fn set_upstream_impl(
        &self,
        repo: &RepositoryInfo,
        upstream: &UpstreamOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        let name = short_name(&upstream.branch, "refs/heads/")?;
        let Some(target) = &upstream.upstream else {
            let r = self
                .ctx
                .run(
                    self.ctx
                        .git(repo)
                        .sub("branch")
                        .flag("--unset-upstream")
                        .arg(&name),
                    opts,
                    &[],
                )
                .await;
            return match r {
                Ok(_) => Ok(()),
                // Unsetting an upstream that is not configured is a no-op for callers.
                Err(e) if stderr_of(&e).contains("has no upstream information") => Ok(()),
                Err(e) => Err(e),
            };
        };
        self.ctx
            .exec(
                self.ctx
                    .git(repo)
                    .sub("branch")
                    .opt("--set-upstream-to", target.as_str())
                    .arg(&name),
                opts,
                &*BRANCH_RULES,
            )
            .await
    }
}

impl BranchPort for BranchCli {
    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        create: &'a BranchCreateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        Box::pin(self.create_impl(repo, create, opts))
    }

    fn delete<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        delete: &'a BranchDeleteOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.delete_impl(repo, delete, opts))
    }

    fn rename<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rename: &'a BranchRenameOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        Box::pin(self.rename_impl(repo, rename, opts))
    }

    fn checkout<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        checkout: &'a CheckoutOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        Box::pin(self.checkout_impl(repo, checkout, opts))
    }

    fn set_upstream<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        upstream: &'a UpstreamOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.set_upstream_impl(repo, upstream, opts))
    }
}
