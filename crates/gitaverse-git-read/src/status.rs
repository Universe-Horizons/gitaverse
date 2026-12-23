//! `StatusCli`: [`StatusPort`] over `git status --porcelain=v2 -z` plus the operation-state
//! files, the ignored directories over `git status --ignored=matching` and ignored paths over
//! `git check-ignore --no-index` (Rust addition). Port of `read/status.ts`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use futures_lite::future::zip;
use gitaverse_domain::{RepositoryInfo, UntrackedMode, WorkingTreeStatus};
use gitaverse_git_parsers::{StatusV2Options, StatusV2Parser};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{FileKind, StatusOptions, StatusPort};

use crate::internal::{ReadContext, aborted_result, decode_text, lines, read_command, run_git};
use crate::op_state::read_operation_state;
use crate::read_engine_error;

fn untracked_flag(mode: UntrackedMode) -> &'static str {
    match mode {
        UntrackedMode::All => "--untracked-files=all",
        UntrackedMode::Normal => "--untracked-files=normal",
        UntrackedMode::No => "--untracked-files=no",
    }
}

/// Working-tree status.
///
/// `git status --porcelain=v2 -z --branch --show-stash --renames --untracked-files=<mode>
/// [--ignored] -- [pathspecs]`, run read-only (`GIT_OPTIONAL_LOCKS=0`, so a held `index.lock`
/// does not block it; the executor still retries a read once on `IndexLocked`). The operation
/// state is read concurrently from the git directory. A remote-tracking upstream is confirmed
/// against `git remote` only when one is reported (the porcelain format prints short names).
/// The remote names are cached per repository while its `config` file keeps its size and
/// modification time; cached names that do not cover the reported upstream are re-read, so a
/// remote defined elsewhere (an included or global config) is still found.
///
/// Errors: `Unsupported` for a bare repository. (TypeScript's `InvalidArgument` for an unknown
/// untracked mode cannot happen: the mode is an enum.)
pub(crate) struct StatusCli {
    ctx: Arc<ReadContext>,
    /// `git remote` output by common directory, with the `config` fingerprint it was read at.
    remotes: Mutex<HashMap<String, RemoteNames>>,
}

/// Size and modification time of a `config` file; `None` when it does not exist.
type ConfigFingerprint = Option<(u64, i64)>;

/// Remote names read while the repository's `config` had fingerprint `config`.
struct RemoteNames {
    config: ConfigFingerprint,
    names: Vec<String>,
}

/// Repositories whose remote names are kept; beyond it the cache starts over.
const MAX_CACHED_REMOTES: usize = 64;

impl StatusCli {
    pub(crate) fn new(ctx: Arc<ReadContext>) -> Self {
        Self {
            ctx,
            remotes: Mutex::default(),
        }
    }

    /// The remote names of `repo` cached at the current `config` fingerprint, if any, and that
    /// fingerprint (`None` when it could not be read: nothing is cached then).
    async fn cached_remotes(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> (Option<Vec<String>>, Option<ConfigFingerprint>) {
        let config = Path::new(repo.common_dir.as_str()).join("config");
        let Ok(stat) = self.ctx.fs.stat(&config, opts).await else {
            return (None, None);
        };
        let fingerprint = stat.map(|st| (st.size, st.mtime_ms));
        let cached = self
            .remotes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(repo.common_dir.as_str())
            .filter(|c| c.config == fingerprint)
            .map(|c| c.names.clone());
        (cached, Some(fingerprint))
    }

    /// Runs `git remote` and caches its names at `fingerprint` (read before it ran, so a
    /// change meanwhile is seen by the next read).
    async fn read_remotes(
        &self,
        repo: &RepositoryInfo,
        fingerprint: Option<ConfigFingerprint>,
        opts: &CallOptions,
    ) -> Result<Vec<String>> {
        let remotes = run_git(
            &self.ctx,
            &read_command(&self.ctx, Some(repo)).sub("remote"),
            opts,
        )
        .await?;
        let names: Vec<String> = lines(&decode_text(&remotes.stdout))
            .into_iter()
            .map(str::to_owned)
            .collect();
        if let Some(config) = fingerprint {
            let mut cache = self.remotes.lock().unwrap_or_else(PoisonError::into_inner);
            if cache.len() >= MAX_CACHED_REMOTES && !cache.contains_key(repo.common_dir.as_str()) {
                cache.clear();
            }
            cache.insert(
                repo.common_dir.as_str().to_owned(),
                RemoteNames {
                    config,
                    names: names.clone(),
                },
            );
        }
        Ok(names)
    }

    async fn status_impl(
        &self,
        repo: &RepositoryInfo,
        status: &StatusOptions,
        opts: &CallOptions,
    ) -> Result<WorkingTreeStatus> {
        aborted_result(opts)?;
        if repo.is_bare || repo.worktree.is_none() {
            return Err(read_engine_error!(
                ErrorCode::Unsupported,
                "status.bare",
                "A bare repository has no working tree status."
            ));
        }
        let mut b = read_command(&self.ctx, Some(repo))
            .sub("status")
            .flag("--porcelain=v2")
            .flag("-z")
            .flag("--branch")
            .flag("--show-stash")
            .flag("--renames")
            .flag(untracked_flag(status.untracked));
        if status.ignored {
            b = b.flag("--ignored");
        }
        b = b.pathspecs(&status.paths);
        let (run, operation) = zip(
            run_git(&self.ctx, &b, opts),
            read_operation_state(&self.ctx.fs, repo, opts),
        )
        .await;
        let run = run?;
        let operation = operation?;
        let mut parsed = StatusV2Parser::new()
            .parse_all(&run.stdout, &StatusV2Options::new(status.untracked))?;
        if parsed
            .upstream
            .as_ref()
            .is_some_and(|u| u.ref_name.as_str().starts_with("refs/remotes/"))
        {
            // Without remote names a local upstream such as `feature/x` would read as
            // remote-tracking.
            let parse = |names: Vec<String>| {
                let mut with_remotes = StatusV2Options::new(status.untracked);
                with_remotes.remotes = Some(names);
                StatusV2Parser::new().parse_all(&run.stdout, &with_remotes)
            };
            let (cached, fingerprint) = self.cached_remotes(repo, opts).await;
            let from_cache = match cached {
                Some(names) => Some(parse(names)?).filter(|p| {
                    p.upstream
                        .as_ref()
                        .is_some_and(|u| u.ref_name.as_str().starts_with("refs/remotes/"))
                }),
                None => None,
            };
            parsed = match from_cache {
                Some(p) => p,
                None => parse(self.read_remotes(repo, fingerprint, opts).await?)?,
            };
        }
        Ok(parsed.into_working_tree_status(operation))
    }

    async fn ignored_entries_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<Vec<String>> {
        aborted_result(opts)?;
        if repo.is_bare || repo.worktree.is_none() {
            return Err(read_engine_error!(
                ErrorCode::Unsupported,
                "status.bare",
                "A bare repository has no working tree status."
            ));
        }
        // `--ignored=matching` reports a directory only when an ignore pattern matches it (so
        // every file that appears below it later is ignored too), and does not walk into it.
        // `ls-files --others --ignored --directory` would also report untracked directories
        // that merely hold nothing but ignored files, where a new file is not ignored.
        let b = read_command(&self.ctx, Some(repo))
            .sub("status")
            .flag("--porcelain=v1")
            .flag("-z")
            .flag("--ignored=matching")
            .flag("--untracked-files=normal")
            .flag("--no-renames")
            .flag("--ignore-submodules=all");
        let run = run_git(&self.ctx, &b, opts).await?;
        Ok(run
            .stdout
            .split(|b| *b == 0)
            .filter_map(|entry| entry.strip_prefix(b"!! "))
            .map(decode_text)
            .collect())
    }

    async fn ignored_directories_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<Vec<String>> {
        let mut entries = self.ignored_entries_impl(repo, opts).await?;
        entries.retain(|path| path.ends_with('/'));
        Ok(entries)
    }
}

impl StatusCli {
    /// `git check-ignore --no-index -z --stdin`: the paths the ignore rules match, tracked or
    /// not (`--no-index`), read from stdin so no path reaches argv. Exit 1 means none matched.
    async fn ignored_paths_impl(
        &self,
        repo: &RepositoryInfo,
        paths: &[String],
        opts: &CallOptions,
    ) -> Result<Vec<String>> {
        aborted_result(opts)?;
        if repo.is_bare || repo.worktree.is_none() {
            return Err(read_engine_error!(
                ErrorCode::Unsupported,
                "status.bare",
                "A bare repository has no working tree status."
            ));
        }
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let mut input = Vec::new();
        for path in paths {
            input.extend_from_slice(path.as_bytes());
            input.push(0);
        }
        let b = read_command(&self.ctx, Some(repo))
            .sub("check-ignore")
            .flag("--no-index")
            .flag("-z")
            .flag("--stdin")
            .stdin(input)
            .expect_exit(&[0, 1]);
        let run = run_git(&self.ctx, &b, opts).await?;
        let matched: std::collections::HashSet<String> = run
            .stdout
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(decode_text)
            .collect();
        Ok(paths
            .iter()
            .filter(|p| matched.contains(p.as_str()))
            .cloned()
            .collect())
    }
}

/// One file of `git ls-files -v --stage -z` that git was told not to look at: its mode, id and
/// path. The tag before it is `S` for `--skip-worktree` and a lower-case letter for
/// `--assume-unchanged`.
fn unwatched(record: &[u8]) -> Option<(String, String, String)> {
    let (tag, rest) = record.split_first()?;
    if !(tag.eq_ignore_ascii_case(&b'S') || tag.is_ascii_lowercase()) {
        return None;
    }
    let rest = decode_text(rest);
    let (facts, path) = rest.split_once('\t')?;
    let mut facts = facts.split_ascii_whitespace();
    let (mode, oid) = (facts.next()?, facts.next()?);
    Some((mode.to_owned(), oid.to_owned(), path.to_owned()))
}

/// `path` as a line of `git hash-object --stdin-paths`: quoted when the path itself would read
/// as more than one line or as a quoted one.
fn stdin_line(path: &str) -> String {
    if !path.contains('\n') && !path.starts_with('"') {
        return format!("{path}\n");
    }
    let quoted = path
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");
    format!("\"{quoted}\"\n")
}

impl StatusCli {
    /// `git ls-files -v --stage -z` names the files with either flag, `git hash-object
    /// --stdin-paths` reads them as `git add` would.
    async fn unwatched_changes_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<Vec<String>> {
        aborted_result(opts)?;
        let Some(root) = repo.worktree.as_ref().filter(|_| !repo.is_bare) else {
            return Err(read_engine_error!(
                ErrorCode::Unsupported,
                "status.bare",
                "A bare repository has no working tree status."
            ));
        };
        let b = read_command(&self.ctx, Some(repo))
            .sub("ls-files")
            .flag("-v")
            .flag("--stage")
            .flag("-z");
        let run = run_git(&self.ctx, &b, opts).await?;
        let (mut changed, mut same_kind) = (Vec::new(), Vec::new());
        for (mode, oid, path) in run.stdout.split(|b| *b == 0).filter_map(unwatched) {
            // Links and submodules are not files that can be compared.
            if !mode.starts_with("100") {
                continue;
            }
            let at = Path::new(root.as_str()).join(&path);
            match self.ctx.fs.stat(&at, opts).await?.map(|s| s.kind) {
                None => {}
                Some(FileKind::File) => same_kind.push((oid, path)),
                Some(_) => changed.push(path),
            }
        }
        if same_kind.is_empty() {
            return Ok(changed);
        }
        let input: String = same_kind.iter().map(|(_, path)| stdin_line(path)).collect();
        let b = read_command(&self.ctx, Some(repo))
            .sub("hash-object")
            .flag("--stdin-paths")
            .stdin(input);
        let run = run_git(&self.ctx, &b, opts).await?;
        let now = decode_text(&run.stdout);
        let mut now = now.lines();
        // A file git gave no id for counts as changed.
        changed.extend(
            same_kind
                .into_iter()
                .filter(|(oid, _)| now.next() != Some(oid))
                .map(|(_, path)| path),
        );
        Ok(changed)
    }
}

impl StatusCli {
    /// `git ls-files --stage -z`, the entries with the mode of a submodule. A conflicted one has
    /// an entry for each side.
    async fn submodule_paths_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<Vec<String>> {
        aborted_result(opts)?;
        if repo.is_bare || repo.worktree.is_none() {
            return Err(read_engine_error!(
                ErrorCode::Unsupported,
                "status.bare",
                "A bare repository has no working tree status."
            ));
        }
        let b = read_command(&self.ctx, Some(repo))
            .sub("ls-files")
            .flag("--stage")
            .flag("-z");
        let run = run_git(&self.ctx, &b, opts).await?;
        let mut paths: Vec<String> = run
            .stdout
            .split(|b| *b == 0)
            .filter_map(|record| record.strip_prefix(b"160000 "))
            .filter_map(|rest| Some(decode_text(rest).split_once('\t')?.1.to_owned()))
            .collect();
        paths.dedup();
        Ok(paths)
    }
}

impl StatusPort for StatusCli {
    fn status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        Box::pin(self.status_impl(repo, status, opts))
    }

    fn ignored_entries<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(self.ignored_entries_impl(repo, opts))
    }

    fn ignored_directories<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(self.ignored_directories_impl(repo, opts))
    }

    fn ignored_paths<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [String],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(self.ignored_paths_impl(repo, paths, opts))
    }

    fn unwatched_changes<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(self.unwatched_changes_impl(repo, opts))
    }

    fn submodule_paths<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(self.submodule_paths_impl(repo, opts))
    }
}
