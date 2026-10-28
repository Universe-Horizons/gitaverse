//! `FileHistoryCli`: [`FileHistoryPort`] over `git log -z --name-status [--follow] -- <path>`.
//! Port of `read/file-history.ts`.

use std::sync::Arc;

use gitaverse_domain::{FileHistoryEntry, RepoRelativePath, RepositoryInfo, Revspec};
use gitaverse_git_exec::GitCommandBuilder;
use gitaverse_git_parsers::{FileHistoryParser, FormatSpec};
use gitaverse_kernel::{CallOptions, ErrorCode, Result, ResultStream, StreamSummary};
use gitaverse_ports::{FileHistoryOptions, FileHistoryPort, Pathspec};

use crate::internal::{
    ReadContext, StreamPipeline, git_count, read_command, settled_stream, stream_parsed,
};
use crate::read_engine_error;

/// Commits that touched one file, newest first, each with the file's name at that commit.
///
/// `git log -z --name-status --format=<fileHistory> [--follow --find-renames]
/// [--max-count=N] [--skip=N] --end-of-options <since|HEAD> -- <path>`; with `--follow`, limit
/// and skip are applied to the produced entries instead (git counts them before following).
/// Merges without a name-status entry produce no entry. Starting from an unborn HEAD yields an
/// empty history.
pub(crate) struct FileHistoryCli {
    ctx: Arc<ReadContext>,
}

impl FileHistoryCli {
    pub(crate) fn new(ctx: Arc<ReadContext>) -> Self {
        Self { ctx }
    }
}

impl FileHistoryPort for FileHistoryCli {
    fn history(
        &self,
        repo: &RepositoryInfo,
        path: &RepoRelativePath,
        history: &FileHistoryOptions,
        opts: &CallOptions,
    ) -> ResultStream<FileHistoryEntry> {
        if path.as_str().is_empty() {
            return settled_stream(Err(read_engine_error!(
                ErrorCode::InvalidArgument,
                "history.path",
                "A path is required."
            )));
        }
        let ctx = Arc::clone(&self.ctx);
        let (repo, path, o) = (repo.clone(), path.clone(), history.clone());
        let follow = history.follow;
        let from_head = history.since.is_none();
        let mut pipeline = StreamPipeline::identity();
        // git applies --skip (and, in some versions, -n) before the --follow filtering, so with
        // follow both are applied here to the entries actually produced.
        if follow {
            pipeline.skip = history.skip.map(u64::from);
            pipeline.limit = history.limit.map(u64::from);
        }
        pipeline.on_git_error = Some(Box::new(move |e, delivered| {
            (from_head && delivered == 0 && e.code() == ErrorCode::UnknownRevision).then_some(Ok(
                StreamSummary {
                    count: 0,
                    partial: false,
                },
            ))
        }));
        stream_parsed(
            &self.ctx,
            move || file_history_command(&ctx, &repo, &path, &o)?.try_build(),
            FileHistoryParser::new(),
            pipeline,
            opts,
        )
    }
}

/// The argv of a file history walk.
///
/// # Errors
///
/// `InvalidArgument` never in practice (`HEAD` is a valid revision).
pub(crate) fn file_history_command(
    ctx: &ReadContext,
    repo: &RepositoryInfo,
    path: &RepoRelativePath,
    o: &FileHistoryOptions,
) -> Result<GitCommandBuilder> {
    let mut b = read_command(ctx, Some(repo))
        .config("log.showSignature", "false")
        .sub("log")
        .flag("-z")
        .flag("--name-status")
        .opt(
            "--format",
            &FormatSpec::file_history(&ctx.format_caps()).format,
        );
    if o.follow {
        b = b.flag("--follow").flag("--find-renames");
    } else {
        if let Some(limit) = o.limit {
            b = b.opt("--max-count", &git_count(limit));
        }
        if let Some(skip) = o.skip.filter(|s| *s > 0) {
            b = b.opt("--skip", &git_count(skip));
        }
    }
    let start = match &o.since {
        Some(rev) => rev.clone(),
        None => Revspec::parse("HEAD")?,
    };
    Ok(b.rev(&start).pathspecs(&[Pathspec::new(path.as_str())]))
}
