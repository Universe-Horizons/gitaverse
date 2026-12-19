//! The commit tree source (design.md §6.1): one recursive tree listing and the blob reads of a
//! commit, within the same budgets and through the same reading tally as the working folder;
//! the model of a commit, cached by commit and detectors version; an excerpt read from a commit;
//! and emptying the cache.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use futures_lite::future::ready;
use gitaverse_app_analysis::repo_key;
use gitaverse_arch_detect::{
    Budget, CACHE_TAG, DETECTORS_VERSION, DiscoverOptions, ReadPlan, plan, skip_dir,
};
use gitaverse_domain::{
    Blob, Oid, RepoId, RepoRelativePath, RepositoryInfo, Revspec, TreeEntryType,
};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{BlobPort, BlobReadOptions, GitEngine};

use crate::ahead::Ahead;
use crate::barrier::redact_matched;
use crate::cache::CachedModel;
use crate::excerpt::{MAX_EXCERPT_BYTES, excerpt_of};
use crate::model::{Cut, SourceFile, TreeEntry, Wanted};
use crate::paths::{check_relative, invalid};
use crate::records::{DiscoveredAt, Excerpt};
use crate::service::ArchitectureService;
use crate::walk::{MAX_FILES, Read, Tally, cut};

/// The mode git gives a symbolic link: neither followed nor read, as in the working folder.
const SYMLINK_MODE: &str = "120000";

/// How many blobs of a commit are read ahead of the one decided on: git's object reader keeps
/// two processes per repository, so a few requests queued keep both busy.
pub(crate) const BLOB_AHEAD: usize = 4;

/// The files of a commit, as discovery sees them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Listed {
    /// The blobs, symbolic links and submodules left out, sorted by path, with their sizes.
    pub(crate) tree: Vec<TreeEntry>,
    /// The listing's cut, when the commit holds more than [`MAX_FILES`] files.
    pub(crate) cuts: Vec<Cut>,
}

/// Whether the working folder's walk would reach the file at `path`: no folder on its way is
/// one [`skip_dir`] names, nor one below the root that holds a [`CACHE_TAG`] file (`tagged`).
/// So a commit is read by the walk rules of the working folder, and a committed
/// `node_modules/` or `.yarn/` never makes parts that the working folder's model lacks.
fn walked(path: &str, tagged: &BTreeSet<&str>) -> bool {
    let Some((dir, _)) = path.rsplit_once('/') else {
        return true;
    };
    let mut end = 0;
    for segment in dir.split('/') {
        end += segment.len();
        let folder = dir.get(..end).unwrap_or(dir);
        if skip_dir(segment) || tagged.contains(folder) {
            return false;
        }
        end += 1;
    }
    true
}

/// Lists the files of the commit `rev` with one recursive listing of at most [`MAX_FILES`]
/// files plus one, so that a longer tree is told apart: it is cut at [`MAX_FILES`] (the first
/// by path) with a [`Cut`]. A file the working folder's walk would not reach is left out
/// ([`walked`]): one under a folder [`skip_dir`] names or under one that holds a [`CACHE_TAG`].
///
/// # Errors
///
/// `UnknownRevision` for `rev`; `Cancelled`; the engine's errors.
pub(crate) async fn list(
    blob: &dyn BlobPort,
    info: &RepositoryInfo,
    rev: &Revspec,
    opts: &CallOptions,
) -> Result<Listed> {
    let max = usize::try_from(MAX_FILES).unwrap_or(usize::MAX);
    let listing = blob
        .ls_tree_recursive(info, rev, Some(max.saturating_add(1)), opts)
        .await?;
    let files: Vec<_> = listing
        .entries
        .into_iter()
        .filter(|e| e.entry_type == TreeEntryType::Blob && e.mode != SYMLINK_MODE)
        .collect();
    // The folders below the root that hold a cache tag: the walk does not enter them.
    let tagged: BTreeSet<&str> = files
        .iter()
        .filter_map(|e| e.path.as_str().rsplit_once('/'))
        .filter(|(_, name)| *name == CACHE_TAG)
        .map(|(dir, _)| dir)
        .collect();
    let mut tree: Vec<TreeEntry> = files
        .iter()
        .filter(|e| walked(e.path.as_str(), &tagged))
        .map(|e| TreeEntry {
            path: Arc::from(e.path.as_str()),
            size: e.size,
        })
        .collect();
    tree.sort();
    let mut cuts = Vec::new();
    if listing.truncated || tree.len() > max {
        tree.truncate(max);
        cuts.push(cut(
            "files listed",
            format!(
                "{MAX_FILES} files is the limit (the rest of the commit's files were left out)"
            ),
        ));
    }
    Ok(Listed { tree, cuts })
}

/// The size the listing gives `w` (0 when it gives none), and whether its blob is to be read
/// at all: not when it is over its `max_bytes` or its path is not a repository path.
fn blob_to_read(w: &Wanted, sizes: &BTreeMap<&str, u64>) -> (u64, bool) {
    let size = sizes.get(&*w.path).copied().unwrap_or(0);
    let wanted = size <= w.max_bytes && RepoRelativePath::parse(&w.path).is_ok();
    (size, wanted)
}

/// The blob of `w` in the commit `rev`, cut at its `max_bytes`.
fn read_blob<'a>(
    blob: &'a dyn BlobPort,
    info: &'a RepositoryInfo,
    rev: &'a Revspec,
    w: &Wanted,
    opts: &'a CallOptions,
) -> BoxFuture<'a, Result<Blob>> {
    let path = RepoRelativePath::parse(&w.path);
    let options = BlobReadOptions {
        max_bytes: Some(w.max_bytes),
    };
    Box::pin(async move {
        let path = path?;
        // No read starts after Stop, even one queued before it.
        opts.cancel.check()?;
        blob.read(info, rev, &path, &options, opts).await
    })
}

/// Reads the files of `plan` from the commit `rev` with [`BlobPort::read`] and each file's
/// byte cap: a truncated blob is over its size limit and skipped, a binary blob is skipped, the
/// rest is decoded lossily, and a file of role `EnvNames` passes through `env_names_only` before
/// it is stored. A blob that is missing is skipped; one that cannot be read is skipped and
/// counted. The bytes in all stay within `max_total_bytes` (from the listing's sizes).
///
/// Up to [`BLOB_AHEAD`] blobs are read ahead of the file decided on, and every decision is made
/// in plan order, exactly as reading one blob at a time would make it. A blob starts only when
/// the bytes in all leave room for it, counting the blobs started and not yet decided at their
/// listed sizes, so no blob that the cut leaves out is read, and only Stop drops a read in
/// flight (git's object reader replaces a process whose answer was dropped).
///
/// # Errors
///
/// `Cancelled` (checked per file).
pub(crate) async fn read(
    blob: &dyn BlobPort,
    info: &RepositoryInfo,
    rev: &Revspec,
    listed: &[TreeEntry],
    plan: &ReadPlan,
    max_total_bytes: u64,
    opts: &CallOptions,
) -> Result<Read> {
    let sizes: BTreeMap<&str, u64> = listed
        .iter()
        .filter_map(|t| t.size.map(|s| (&*t.path, s)))
        .collect();
    let wanted = &plan.wanted;
    let mut out = Read::default();
    let mut tally = Tally::default();
    let mut ahead: Ahead<'_, Option<Result<Blob>>> = Ahead::new();
    // The next planned file to consider starting, and the listed sizes of the blobs started and
    // not yet decided.
    let mut next = 0_usize;
    let mut ahead_bytes = 0_u64;
    for (i, w) in wanted.iter().enumerate() {
        opts.cancel.check()?;
        while next < i.saturating_add(BLOB_AHEAD)
            && tally.over_total == 0
            && let Some(ahead_of) = wanted.get(next)
        {
            let (size, to_read) = blob_to_read(ahead_of, &sizes);
            if !to_read {
                ahead.push(Box::pin(ready(None)));
                next += 1;
                continue;
            }
            if tally.total.saturating_add(ahead_bytes).saturating_add(size) > max_total_bytes {
                break;
            }
            opts.cancel.check()?;
            let reading = read_blob(blob, info, rev, ahead_of, opts);
            ahead.push(Box::pin(async move { Some(reading.await) }));
            ahead_bytes = ahead_bytes.saturating_add(size);
            next += 1;
        }
        let (size, to_read) = blob_to_read(w, &sizes);
        let fetched = if i < next {
            if to_read {
                ahead_bytes = ahead_bytes.saturating_sub(size);
            }
            ahead.next().await.flatten()
        } else {
            next = i + 1;
            None
        };

        // The decisions of a read of one blob at a time, in plan order.
        if size > w.max_bytes {
            tally.too_long += 1;
            continue;
        }
        if tally.over(size, max_total_bytes) {
            continue;
        }
        if RepoRelativePath::parse(&w.path).is_err() {
            tally.unreadable += 1;
            continue;
        }
        let found = match fetched {
            Some(found) => found,
            // Not started: nothing is ahead of it (the bytes in all left no room before the
            // files ahead of it were decided), so it is read now.
            None => ahead.beside(read_blob(blob, info, rev, w, opts)).await,
        };
        let found = match found {
            Ok(found) => found,
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(e) if e.code() == ErrorCode::NotFound => continue,
            Err(e) => {
                tracing::debug!(path = %w.path, code = %e.code(), "architecture: a blob cannot be read");
                tally.unreadable += 1;
                continue;
            }
        };
        if found.truncated {
            tally.too_long += 1;
            continue;
        }
        if found.info.is_binary {
            tally.binary += 1;
            continue;
        }
        tally.keep(w, &found.bytes, &mut out.files);
    }
    out.cuts = tally.cuts(max_total_bytes);
    Ok(out)
}

/// The name of a repository's folder: the system's name when no root manifest names it.
fn repo_name(info: &RepositoryInfo) -> Option<String> {
    let path = info
        .worktree
        .as_ref()
        .map_or_else(|| info.git_dir.as_str(), |w| w.as_str());
    let name = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default();
    let name = if info.worktree.is_none() {
        name.strip_suffix(".git").unwrap_or(name)
    } else {
        name
    };
    (!name.is_empty()).then(|| name.to_owned())
}

/// The path the settings of a repository are read for.
fn repo_path(info: &RepositoryInfo) -> &str {
    info.worktree
        .as_ref()
        .map_or_else(|| info.git_dir.as_str(), |w| w.as_str())
}

impl ArchitectureService {
    /// The model of the commit `rev` resolves to in the open repository `repo`, as discovered
    /// from its files (no override is applied), with the commit and its author time.
    ///
    /// The model is read from the cache when this commit was discovered before by the same
    /// detectors version. Otherwise the commit's tree is listed (at most 200,000 files), the
    /// files `plan` wants are read from git within the budgets of the working folder (binary and
    /// truncated blobs skipped, `.env` files reduced to their names before anything else sees
    /// them), discovery runs on the blocking pool with the options of the working folder, every
    /// `matched` text passes the credential rules once more, and the model is cached.
    ///
    /// # Errors
    ///
    /// `NotFound` (`architecture.repoNotOpen`) when the repository is not open;
    /// `InvalidArgument` for a revision that could never be one; `UnknownRevision` when it does
    /// not resolve to a commit; `Cancelled`; `Internal` for a defect of the assembler; the
    /// engine's errors.
    pub async fn discover_at(
        &self,
        repo: &RepoId,
        rev: &str,
        opts: &CallOptions,
    ) -> Result<DiscoveredAt> {
        let (info, engine) = self.resolve(repo)?;
        let oid = engine
            .log
            .rev_parse(&info, &Revspec::parse(rev)?, opts)
            .await?;
        self.model_at(&info, &engine, &oid, opts).await
    }

    /// The model of the commit `oid` (see [`discover_at`](Self::discover_at)).
    pub(crate) async fn model_at(
        &self,
        info: &RepositoryInfo,
        engine: &GitEngine,
        oid: &Oid,
        opts: &CallOptions,
    ) -> Result<DiscoveredAt> {
        opts.cancel.check()?;
        let key = repo_key(info);
        match self.cache.get(&key, oid.as_str(), opts).await {
            Ok(Some(hit)) => {
                return Ok(DiscoveredAt {
                    model: hit.model,
                    oid: hit.oid,
                    time: hit.time,
                    cached: true,
                });
            }
            Ok(None) => {}
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(e) => tracing::debug!(code = %e.code(), "architecture: the cache cannot be read"),
        }
        let commit = engine.log.commit(info, oid, opts).await?;
        let rev = Revspec::parse(oid.as_str())?;
        let blob = engine.blob.as_ref();
        let listed = list(blob, info, &rev, opts).await?;
        let mut cuts = listed.cuts.clone();
        let budget = Budget::default();
        let planned = plan(&listed.tree, &budget);
        cuts.extend(planned.cuts.iter().cloned());
        let reading = read(
            blob,
            info,
            &rev,
            &listed.tree,
            &planned,
            budget.max_total_bytes,
            opts,
        )
        .await?;
        cuts.extend(reading.cuts);
        opts.cancel.check()?;
        let options = DiscoverOptions {
            root_name: repo_name(info),
            layers: self.deps.settings.layers(repo_path(info)),
            cuts,
            ..DiscoverOptions::default()
        };
        let files: Vec<SourceFile> = reading.files;
        let mut model = self.run_discover(listed.tree, files, options).await?;
        let redacted = redact_matched(&mut model);
        opts.cancel.check()?;
        let cached = CachedModel {
            detectors: DETECTORS_VERSION,
            oid: oid.as_str().to_owned(),
            time: commit.author.time,
            model,
        };
        let stored = match self.cache.put(&key, &cached, opts).await {
            Ok(stored) => stored,
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(e) => {
                tracing::debug!(code = %e.code(), "architecture: the cache cannot be written");
                false
            }
        };
        tracing::debug!(
            files_listed = cached.model.coverage.files_listed,
            files_read = cached.model.coverage.files_read,
            cuts = cached.model.coverage.cuts.len(),
            redacted,
            stored,
            "architecture discovered at a commit"
        );
        Ok(DiscoveredAt {
            model: cached.model,
            oid: cached.oid,
            time: cached.time,
            cached: false,
        })
    }

    /// The `lines` lines from line `start` (1-based) of the file at the repository-relative
    /// `path` in the commit `rev` resolves to, with 3 lines of context on each side, each cut at
    /// 400 characters; the values of an `.env` file (or of a file the credential rules name)
    /// masked, as [`excerpt`](Self::excerpt) does. The cited range is clamped to the file.
    ///
    /// # Errors
    ///
    /// `NotFound` (`architecture.repoNotOpen`) when the repository is not open, and
    /// (`architecture.excerpt.missing`) for a file the commit does not hold; `InvalidArgument`
    /// for a path that is not relative or holds `..`, a revision that could never be one, and a
    /// file larger than 2 MiB or binary; `UnknownRevision` when `rev` does not resolve to a
    /// commit; `Cancelled`; the engine's errors.
    pub async fn excerpt_at(
        &self,
        repo: &RepoId,
        rev: &str,
        path: &str,
        start: u32,
        lines: u32,
        opts: &CallOptions,
    ) -> Result<Excerpt> {
        check_relative(path)?;
        let (info, engine) = self.resolve(repo)?;
        let oid = engine
            .log
            .rev_parse(&info, &Revspec::parse(rev)?, opts)
            .await?;
        let rel = RepoRelativePath::parse(path)?;
        let options = BlobReadOptions {
            max_bytes: Some(MAX_EXCERPT_BYTES),
        };
        let found = match engine
            .blob
            .read(&info, &Revspec::parse(oid.as_str())?, &rel, &options, opts)
            .await
        {
            Ok(found) => found,
            Err(e) if e.code() == ErrorCode::NotFound => {
                return Err(AppError::new(
                    ErrorCode::NotFound,
                    Message::new("architecture.excerpt.missing", "{path} does not exist.")
                        .with_param("path", path.to_owned()),
                ));
            }
            Err(e) => return Err(e),
        };
        if found.truncated {
            return Err(invalid(
                "architecture.excerpt.tooLarge",
                "{path} is too large to show.",
                path,
            ));
        }
        if found.info.is_binary || crate::paths::is_binary(&found.bytes) {
            return Err(invalid(
                "architecture.excerpt.binary",
                "{path} is a binary file.",
                path,
            ));
        }
        let text = String::from_utf8_lossy(&found.bytes);
        Ok(excerpt_of(path, &text, start, lines))
    }

    /// Empties the cache of models (and of ages answers), the last model kept for each working
    /// folder, and the cache of flows results: the next discovery of a folder reads it again.
    /// The consent records of flows are kept.
    ///
    /// # Errors
    ///
    /// `Cancelled`; the document store's errors.
    pub async fn clear_cache(&self, opts: &CallOptions) -> Result<()> {
        self.cache.clear(opts).await?;
        self.flows.cache.clear(opts).await
    }
}

#[cfg(test)]
#[path = "commit_tests.rs"]
mod tests;
