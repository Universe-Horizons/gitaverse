//! `TagCli`: lightweight, annotated and signed tags (F-057, F-061 via create with `force`).
//! Port of `write/tag.ts`.

use std::sync::{Arc, LazyLock};

use gitaverse_domain::{Ref, RefName, RepositoryInfo};
use gitaverse_kernel::{BoxFuture, CallOptions, DetailValue, ErrorCode, Result};
use gitaverse_ports::{SignMode, TagCreateOptions, TagPort};

use crate::internal::{Refinement, WriteContext, invalid_argument, recode, short_name};

static TAG_RULES: LazyLock<[Refinement; 1]> = LazyLock::new(|| {
    [Refinement::new(
        "error.git.tagNotFound",
        r"^error: tag '[^']*' not found",
        true,
        ErrorCode::NotFound,
        "The tag does not exist.",
    )]
});

/// Git CLI implementation of [`TagPort`].
#[derive(Debug, Clone)]
pub(crate) struct TagCli {
    ctx: Arc<WriteContext>,
}

impl TagCli {
    pub(crate) fn new(ctx: Arc<WriteContext>) -> Self {
        Self { ctx }
    }

    /// `git tag [-f] [-a|-s|--no-sign] [-F -] <name> [<target>]`; the message goes through
    /// stdin. A signed tag without a message gets an empty one (signing needs an annotated
    /// tag).
    async fn create_impl(
        &self,
        repo: &RepositoryInfo,
        create: &TagCreateOptions,
        opts: &CallOptions,
    ) -> Result<Ref> {
        let name = short_name(&create.name, "refs/tags/")?;
        if create.message.as_deref().is_some_and(|m| m.contains('\0')) {
            return Err(invalid_argument(
                "error.write.tagMessageNul",
                "A tag message must not contain NUL.",
                &[],
            ));
        }
        let mut b = self.ctx.git(repo).sub("tag");
        if create.force {
            b = b.flag("-f");
        }
        let annotated = create.message.is_some() || create.sign == SignMode::Sign;
        if create.sign == SignMode::Sign {
            b = b.flag("-s");
        } else if annotated {
            b = b.flag("-a");
        }
        if create.sign == SignMode::NoSign {
            b = b.flag("--no-sign");
        }
        // `git tag` strips `#` lines by default even with -F; keep the message as given (like
        // `git commit -F`, which only trims whitespace).
        if annotated {
            b = b
                .flag("--cleanup=whitespace")
                .opt("-F", "-")
                .stdin(create.message.as_deref().unwrap_or(""));
        }
        b = b.arg(&name);
        if let Some(target) = &create.target {
            b = b.rev(target);
        }
        if let Err(e) = self.ctx.run(b, opts, &*TAG_RULES).await {
            if e.details().get("reason").and_then(DetailValue::as_str) == Some("signingFailed") {
                return Err(recode(
                    &e,
                    ErrorCode::AuthFailed,
                    "error.git.signingFailed",
                    "Signing the tag failed.",
                    Vec::new(),
                ));
            }
            return Err(e);
        }
        self.ctx.read_ref(repo, &create.name, opts).await
    }

    /// `git tag -d <name>`.
    async fn delete_impl(
        &self,
        repo: &RepositoryInfo,
        name: &RefName,
        opts: &CallOptions,
    ) -> Result<()> {
        let short = short_name(name, "refs/tags/")?;
        self.ctx
            .exec(
                self.ctx.git(repo).sub("tag").flag("-d").arg(&short),
                opts,
                &*TAG_RULES,
            )
            .await
    }
}

impl TagPort for TagCli {
    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        create: &'a TagCreateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        Box::pin(self.create_impl(repo, create, opts))
    }

    fn delete<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a RefName,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.delete_impl(repo, name, opts))
    }
}
