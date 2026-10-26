//! [`BlameCli`]: `BlamePort` over `git blame --porcelain`, streamed and parsed incrementally.
//! Port of `blame/blame-cli.ts`.

use gitaverse_domain::{Oid, RepoRelativePath, RepositoryInfo, Revspec};
use gitaverse_git_exec::{GitCommandBuilder, RunOptions};
use gitaverse_git_read::internal::{
    ReadContext, StreamPipeline, decode_text, read_command, run_git_with, stream_parsed,
};
use gitaverse_git_read::read_engine_error;
use gitaverse_kernel::{CallOptions, ErrorCode, Result, ResultStream};
use gitaverse_ports::{BlameHunk, BlameOptions, BlamePort, Pathspec};

use crate::porcelain_parser::{BlamePorcelainParser, is_full_oid};

/// Upper bound for the `rev-parse` output that resolves a revision (a 64 digit id plus LF).
const RESOLVE_MAX_BYTES: usize = 4096;

/// The argv of a blame: `blame --porcelain [-w] [-M] [-C] <rev> -- <path>`.
///
/// `blame` does not understand `--end-of-options`, so the builder omits it; revisions cannot
/// start with `-` (the [`Revspec`] invariant) and the path comes after `--`.
pub fn blame_command(
    ctx: &ReadContext,
    repo: &RepositoryInfo,
    rev: &Revspec,
    path: &RepoRelativePath,
    opts: BlameOptions,
) -> GitCommandBuilder {
    let mut b = read_command(ctx, Some(repo))
        .sub("blame")
        .flag("--porcelain");
    if opts.ignore_whitespace {
        b = b.flag("-w");
    }
    if opts.moves {
        b = b.flag("-M");
    }
    if opts.copies {
        b = b.flag("-C");
    }
    b.rev(rev).pathspecs(&[Pathspec::new(path.as_str())])
}

/// Blame without caching; see [`CachingBlamePort`](crate::CachingBlamePort) for the cached
/// form.
#[derive(Debug, Clone)]
pub struct BlameCli {
    ctx: ReadContext,
}

impl BlameCli {
    /// The port over `ctx` (the blame module never reads objects, so a context built with
    /// [`ReadContext::without_pool`] is enough).
    pub fn new(ctx: ReadContext) -> Self {
        Self { ctx }
    }

    /// Resolves `rev` to the id of the commit it names (`rev-parse --verify <rev>^{commit}`), so
    /// a result can be cached against an immutable key. A full object id is returned unchanged
    /// without running git (a missing or non-commit id then fails in the blame itself).
    ///
    /// # Errors
    ///
    /// git's classified error (`UnknownRevision` for an unknown revision), `ParseError` when git
    /// did not print a commit id, the cancellation reason.
    pub async fn resolve(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        opts: &CallOptions,
    ) -> Result<Oid> {
        if is_full_oid(rev.as_str()) {
            return Oid::parse(rev.as_str());
        }
        let peeled = Revspec::parse(&format!("{rev}^{{commit}}"))?;
        let b = read_command(&self.ctx, Some(repo))
            .sub("rev-parse")
            .flag("--verify")
            .rev(&peeled);
        let limits = RunOptions {
            max_stdout_bytes: Some(RESOLVE_MAX_BYTES),
        };
        let out = run_git_with(&self.ctx, &b, limits, opts).await?;
        let text = decode_text(&out.stdout);
        let text = text.trim();
        if !is_full_oid(text) {
            return Err(read_engine_error!(
                ErrorCode::ParseError,
                "blame.resolve",
                "git did not print a commit id."
            ));
        }
        Oid::parse(text)
    }
}

impl BlamePort for BlameCli {
    fn blame(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        path: &RepoRelativePath,
        blame: &BlameOptions,
        opts: &CallOptions,
    ) -> ResultStream<BlameHunk> {
        // TS refuses an empty path here; `RepoRelativePath` is never empty.
        let b = blame_command(&self.ctx, repo, rev, path, *blame);
        stream_parsed(
            &self.ctx,
            move || b.try_build(),
            BlamePorcelainParser::new(),
            StreamPipeline::identity(),
            opts,
        )
    }
}
