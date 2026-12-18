//! `BlobCli`: [`BlobPort`] over the `cat-file --batch-command` pool (small objects), a
//! streaming `cat-file <type> <oid>` for big ones (inside the pool), and `git ls-tree` (one
//! level, or the whole tree with `-r` in one process). Port of `read/blob.ts`.

use std::sync::Arc;

use futures_lite::StreamExt;
use gitaverse_domain::{
    Blob, BlobInfo, Oid, RepoRelativePath, RepositoryInfo, Revspec, TreeEntry, TreeEntryType,
    sniff_binary, sniff_mime,
};
use gitaverse_git_exec::{ObjectInfo, ObjectReadOptions};
use gitaverse_git_parsers::{LsTreeParser, StreamingParser};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{BlobPort, BlobReadOptions, TreeListing};

use crate::internal::{
    ReadContext, StreamPipeline, aborted_result, decode_text, has_control_char, is_abort,
    read_command, run_git, stream_parsed,
};
use crate::read_engine_error;

/// Bytes read for `info` (the binary and MIME sniffers look at the first 8000 bytes).
pub const SNIFF_BYTES: u64 = 8192;

fn path_missing(path: &str) -> AppError {
    read_engine_error!(
        ErrorCode::NotFound,
        "blob.missing",
        "The path {path} does not exist at this revision.",
        path = path
    )
}

/// `UnknownRevision` for a failed lookup of `rev` itself; other failures are kept.
fn unknown_revision(rev: &Revspec, e: AppError) -> AppError {
    if !matches!(e.code(), ErrorCode::NotFound | ErrorCode::UnknownRevision) {
        return e;
    }
    read_engine_error!(
        ErrorCode::UnknownRevision,
        "blob.unknownRevision",
        "Unknown revision {rev}.",
        rev = rev.as_str()
    )
}

fn not_blob(object_type: &str, path: &str) -> Result<()> {
    if object_type == "blob" {
        return Ok(());
    }
    Err(read_engine_error!(
        ErrorCode::NotFound,
        "blob.notFile",
        "The path {path} is not a file.",
        path = path
    )
    .with_detail("objectType", object_type))
}

fn blob_info(sample: &[u8], size: u64, path: &str) -> BlobInfo {
    BlobInfo {
        is_binary: sniff_binary(sample),
        mime: sniff_mime(sample, Some(path)).map(str::to_owned),
        size,
    }
}

/// File contents and trees at revisions.
///
/// Objects are addressed as `<rev>:<path>` through the repository's object pool, which reads
/// objects up to its inline size in its long-lived processes and streams bigger ones with a
/// separate `cat-file` capped at `max_bytes` (`Blob::truncated`). A missing object is
/// `NotFound` when `rev` itself resolves and `UnknownRevision` otherwise; a path naming a tree
/// or a submodule is `NotFound` for `read`/`info`. Paths with a line break cannot travel on the
/// pool's line protocol and are resolved first with `rev-parse` (argv).
pub(crate) struct BlobCli {
    ctx: Arc<ReadContext>,
}

impl BlobCli {
    pub(crate) fn new(ctx: Arc<ReadContext>) -> Self {
        Self { ctx }
    }

    async fn read_impl(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        path: &RepoRelativePath,
        read: &BlobReadOptions,
        opts: &CallOptions,
    ) -> Result<Blob> {
        aborted_result(opts)?;
        let spec = self.spec(repo, rev, path, opts).await?;
        let content = match self
            .ctx
            .pool(repo)
            .read(
                &spec,
                ObjectReadOptions {
                    max_bytes: read.max_bytes,
                },
                opts,
            )
            .await
        {
            Ok(c) => c,
            Err(e) => return Err(self.missing(repo, rev, path, e, opts).await),
        };
        not_blob(&content.object_type, path.as_str())?;
        let size = content.size;
        let mut bytes = content.body;
        if let Some(cap) = read
            .max_bytes
            .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
            && bytes.len() > cap
        {
            bytes.truncate(cap);
        }
        let truncated = u64::try_from(bytes.len()).unwrap_or(u64::MAX) < size;
        let info = blob_info(&bytes, size, path.as_str());
        Ok(Blob {
            oid: content.oid,
            size,
            bytes,
            truncated,
            info,
        })
    }

    /// The id of the tree at `path` of `rev` (the root tree when `None`).
    async fn tree_oid(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        path: Option<&RepoRelativePath>,
        opts: &CallOptions,
    ) -> Result<Oid> {
        let spec = match path {
            None => format!("{rev}^{{tree}}"),
            Some(p) => self.spec(repo, rev, p, opts).await?,
        };
        let info: ObjectInfo = match self.ctx.pool(repo).info(&spec, opts).await {
            Ok(info) => info,
            Err(e) => {
                return Err(match path {
                    None => unknown_revision(rev, e),
                    Some(p) => self.missing(repo, rev, p, e, opts).await,
                });
            }
        };
        if info.object_type != "tree" {
            return Err(read_engine_error!(
                ErrorCode::NotFound,
                "lsTree.notTree",
                "The path {path} is not a directory.",
                path = path.map_or("", RepoRelativePath::as_str)
            ));
        }
        Ok(info.oid)
    }

    async fn ls_tree_impl(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        path: Option<&RepoRelativePath>,
        opts: &CallOptions,
    ) -> Result<Vec<TreeEntry>> {
        aborted_result(opts)?;
        let tree = self.tree_oid(repo, rev, path, opts).await?;
        let b = read_command(&self.ctx, Some(repo))
            .sub("ls-tree")
            .flag("-z")
            .flag("--long")
            // An object id is a valid revision.
            .rev(&Revspec::from(tree));
        let run = run_git(&self.ctx, &b, opts).await?;
        let parsed = LsTreeParser::new().parse_all(&run.stdout)?;
        let Some(dir) = path else {
            return Ok(parsed);
        };
        // ls-tree of a subtree reports names relative to it; the port reports repository paths.
        parsed
            .into_iter()
            .map(|mut e| {
                e.path = RepoRelativePath::parse(&format!("{dir}/{}", e.path))?;
                Ok(e)
            })
            .collect()
    }

    /// One `git ls-tree -r -z --long` of the root tree of `rev` (resolved and checked as
    /// [`ls_tree_impl`](Self::ls_tree_impl) does), streamed: tree entries are dropped, and git
    /// is stopped once one entry more than `limit` has been parsed, so memory stays bounded by
    /// the limit.
    async fn ls_tree_recursive_impl(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        limit: Option<usize>,
        opts: &CallOptions,
    ) -> Result<TreeListing> {
        aborted_result(opts)?;
        let tree = self.tree_oid(repo, rev, None, opts).await?;
        let cmd = read_command(&self.ctx, Some(repo))
            .sub("ls-tree")
            .flag("-r")
            .flag("-z")
            .flag("--long")
            .rev(&Revspec::from(tree))
            .try_build()?;
        let mut pipeline =
            StreamPipeline::new(|e: TreeEntry| (e.entry_type != TreeEntryType::Tree).then_some(e));
        // One more than the limit tells whether entries were left out.
        pipeline.limit = limit.map(|n| u64::try_from(n).unwrap_or(u64::MAX).saturating_add(1));
        let mut stream = stream_parsed(
            &self.ctx,
            move || Ok(cmd),
            LsTreeParser::new(),
            pipeline,
            opts,
        );
        let mut entries = Vec::new();
        while let Some(entry) = stream.next().await {
            entries.push(entry);
        }
        stream.completion().await?;
        let truncated = limit.is_some_and(|n| entries.len() > n);
        if let Some(n) = limit {
            entries.truncate(n);
        }
        Ok(TreeListing::sorted(entries, truncated))
    }

    /// The object name of `path` at `rev`: `<rev>:<path>` for the pool, or (a path with a line
    /// break, which the pool's line protocol cannot carry) the object id from `rev-parse`.
    async fn spec(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        path: &RepoRelativePath,
        opts: &CallOptions,
    ) -> Result<String> {
        if rev.as_str().is_empty()
            || rev.as_str().starts_with('-')
            || has_control_char(rev.as_str())
        {
            return Err(read_engine_error!(
                ErrorCode::InvalidArgument,
                "blob.rev",
                "Invalid revision."
            ));
        }
        if path.as_str().is_empty() || path.as_str().contains('\0') {
            return Err(read_engine_error!(
                ErrorCode::InvalidArgument,
                "blob.path",
                "Invalid path."
            ));
        }
        if !path.as_str().contains(['\r', '\n']) {
            return Ok(format!("{rev}:{path}"));
        }
        let b = read_command(&self.ctx, Some(repo))
            .sub("rev-parse")
            .flag("--verify")
            .flag("-q")
            .arg(&format!("{rev}:{path}"))
            .expect_exit(&[0, 1]);
        let run = run_git(&self.ctx, &b, opts).await?;
        let oid = Oid::parse(decode_text(&run.stdout).trim());
        match oid {
            Ok(oid) if run.exit_code == 0 => Ok(oid.into_string()),
            _ => match self.ctx.pool(repo).info(rev.as_str(), opts).await {
                Err(e) => Err(unknown_revision(rev, e)),
                Ok(_) => Err(path_missing(path.as_str())),
            },
        }
    }

    /// Maps a failed lookup of `<rev>:<path>`: `UnknownRevision` when `rev` itself is missing.
    async fn missing(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        path: &RepoRelativePath,
        e: AppError,
        opts: &CallOptions,
    ) -> AppError {
        if e.code() != ErrorCode::NotFound {
            return e;
        }
        match self.ctx.pool(repo).info(rev.as_str(), opts).await {
            Err(e) if is_abort(&e) => e,
            Err(e) => unknown_revision(rev, e),
            Ok(_) => path_missing(path.as_str()),
        }
    }
}

impl BlobPort for BlobCli {
    fn read<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        read: &'a BlobReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Blob>> {
        Box::pin(self.read_impl(repo, rev, path, read, opts))
    }

    fn info<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BlobInfo>> {
        Box::pin(async move {
            let read = BlobReadOptions {
                max_bytes: Some(SNIFF_BYTES),
            };
            Ok(self.read_impl(repo, rev, path, &read, opts).await?.info)
        })
    }

    fn ls_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: Option<&'a RepoRelativePath>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        Box::pin(self.ls_tree_impl(repo, rev, path, opts))
    }

    fn ls_tree_recursive<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        limit: Option<usize>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<TreeListing>> {
        Box::pin(self.ls_tree_recursive_impl(repo, rev, limit, opts))
    }
}
