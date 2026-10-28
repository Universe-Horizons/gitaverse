//! `GraphSourceCli`: [`GraphSourcePort`] over `git log -z --format=<FormatSpec::graph>`, parsed
//! by `GraphRecordParser` into columnar batches. Port of `read/graph-source.ts`.

use std::sync::Arc;

use gitaverse_domain::{RepositoryInfo, Revspec};
use gitaverse_git_exec::GitCommandBuilder;
use gitaverse_git_parsers::{
    DEFAULT_GRAPH_BATCH_SIZE, FormatSpec, GraphRecordParser, GraphRecordParserOptions,
};
use gitaverse_graph::GraphOrder;
use gitaverse_kernel::{CallOptions, Result, ResultStream, StreamSummary};
use gitaverse_ports::{ColumnarBatch, GraphQuery, GraphSourcePort};

use crate::internal::{
    ReadContext, StreamPipeline, git_count, read_command, settled_stream, stream_parsed,
};

/// Streams a revision walk:
///
/// `git log -z --format=<graph> --topo-order|--date-order [--first-parent] [--max-count=N]
/// [--skip=N] [--since=@T] [--until=@T] [--extended-regexp --author=P...] --end-of-options
/// <include>... ^<exclude>... -- [pathspecs]`
///
/// An empty `include` yields an empty stream without running git. `log.showSignature` is forced
/// off so no signature text can enter the record stream.
pub(crate) struct GraphSourceCli {
    ctx: Arc<ReadContext>,
    batch_size: Option<usize>,
}

impl GraphSourceCli {
    pub(crate) fn new(ctx: Arc<ReadContext>, batch_size: Option<usize>) -> Self {
        Self { ctx, batch_size }
    }
}

impl GraphSourcePort for GraphSourceCli {
    fn stream(
        &self,
        repo: &RepositoryInfo,
        query: &GraphQuery,
        opts: &CallOptions,
    ) -> ResultStream<ColumnarBatch> {
        if query.include.is_empty() {
            return settled_stream(Ok(StreamSummary {
                count: 0,
                partial: false,
            }));
        }
        let parser = GraphRecordParser::new(GraphRecordParserOptions {
            object_format: repo.object_format,
            batch_size: self.batch_size.unwrap_or(DEFAULT_GRAPH_BATCH_SIZE),
            first_parent: query.first_parent,
        });
        let parser = match parser {
            Ok(p) => p,
            Err(e) => return settled_stream(Err(e)),
        };
        let ctx = Arc::clone(&self.ctx);
        let repo = repo.clone();
        let query = query.clone();
        stream_parsed(
            &self.ctx,
            move || graph_command(&ctx, &repo, &query)?.try_build(),
            parser,
            StreamPipeline::identity(),
            opts,
        )
    }
}

/// The argv of a graph walk (public in the crate for argv snapshot tests and properties).
///
/// # Errors
///
/// `InvalidArgument` when an exclude tip cannot be prefixed with `^` (it always can: a
/// [`Revspec`] never starts with `-`).
pub(crate) fn graph_command(
    ctx: &ReadContext,
    repo: &RepositoryInfo,
    q: &GraphQuery,
) -> Result<GitCommandBuilder> {
    let mut b = read_command(ctx, Some(repo))
        .config("log.showSignature", "false")
        .sub("log")
        .flag("-z")
        .opt("--format", &FormatSpec::graph(&ctx.format_caps()).format)
        .flag(if q.order == GraphOrder::Date {
            "--date-order"
        } else {
            "--topo-order"
        });
    if q.first_parent {
        b = b.flag("--first-parent");
    }
    if let Some(limit) = q.limit {
        b = b.opt("--max-count", &git_count(limit));
    }
    if let Some(skip) = q.skip.filter(|s| *s > 0) {
        b = b.opt("--skip", &git_count(skip));
    }
    if let Some(since) = q.since {
        b = b.opt("--since", &format!("@{since}"));
    }
    if let Some(until) = q.until {
        b = b.opt("--until", &format!("@{until}"));
    }
    // Author patterns are extended regular expressions, like the in-memory model's.
    if !q.authors.is_empty() {
        b = b.flag("--extended-regexp");
    }
    for a in &q.authors {
        b = b.opt("--author", a);
    }
    for r in &q.include {
        b = b.rev(r);
    }
    // '^' + a revision is still a revision; the builder re-validates it.
    for r in &q.exclude {
        b = b.rev(&Revspec::parse(&format!("^{r}"))?);
    }
    Ok(b.pathspecs(&q.paths))
}
