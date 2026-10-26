//! `DiscoveryCli`: [`RepositoryDiscoveryPort`] over `git rev-parse`, `git symbolic-ref`,
//! `git init` and the operation-state files. Port of `read/discovery.ts`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_lite::future::zip;
use gitaverse_domain::{HeadState, RefName, RepositoryInfo, RepositoryOperationState, Revspec};
use gitaverse_git_parsers::{DiscoveredRepository, RevParseParser};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{FileKind, InitOptions, RepositoryDiscoveryPort};

use crate::internal::{
    ReadContext, aborted_result, decode_text, lines, read_command, run_git, write_command,
};
use crate::op_state::read_operation_state;
use crate::read_engine_error;

/// The flags of [`RevParseParser::ARGS`] between `rev-parse` and the trailing `HEAD`, with
/// `--git-dir` replaced by `--absolute-git-dir`: the command builder refuses `--git-dir` (as the
/// global option it would redirect the repository), and under `--path-format=absolute` both
/// print the same line.
fn rev_parse_flags() -> impl Iterator<Item = &'static str> {
    let args = &RevParseParser::ARGS;
    let inner = args
        .get(1..args.len().saturating_sub(1))
        .unwrap_or_default();
    inner.iter().map(|f| {
        if *f == "--git-dir" {
            "--absolute-git-dir"
        } else {
            *f
        }
    })
}

fn head_rev() -> Result<Revspec> {
    Revspec::parse("HEAD")
}

/// `^[A-Za-z]:[\\/]` or a UNC path.
fn is_windows_path(p: &str) -> bool {
    let b = p.as_bytes();
    let drive = b.len() >= 3
        && b.first().is_some_and(u8::is_ascii_alphabetic)
        && b.get(1) == Some(&b':')
        && matches!(b.get(2), Some(b'\\' | b'/'));
    drive || p.starts_with("\\\\")
}

fn is_absolute_path(p: &str) -> bool {
    p.starts_with('/') || is_windows_path(p)
}

fn is_sep(c: char, win: bool) -> bool {
    c == '/' || (win && c == '\\')
}

/// Length of the root of `p` (`/`, `C:\`, `\\`), 0 for a relative path.
fn root_len(p: &str, win: bool) -> usize {
    if win {
        if p.starts_with("\\\\") {
            2
        } else if is_windows_path(p) {
            3
        } else {
            usize::from(p.starts_with(['/', '\\']))
        }
    } else {
        usize::from(p.starts_with('/'))
    }
}

/// `p` without trailing separators (keeping the root).
fn trim_trailing(p: &str, win: bool) -> &str {
    let root = root_len(p, win);
    let mut end = p.len();
    while end > root && p[..end].ends_with(|c| is_sep(c, win)) {
        end -= 1;
    }
    &p[..end]
}

/// `path.dirname` of Node (`posix` or `win32` rules).
fn dirname(p: &str, win: bool) -> String {
    let root = root_len(p, win);
    let trimmed = trim_trailing(p, win);
    let tail = trimmed.get(root..).unwrap_or_default();
    match tail.rfind(|c| is_sep(c, win)) {
        Some(i) => {
            let dir = trim_trailing(&trimmed[..root + i], win);
            if dir.len() < root {
                trimmed[..root].to_owned()
            } else {
                dir.to_owned()
            }
        }
        None if root > 0 => p[..root].to_owned(),
        None => ".".to_owned(),
    }
}

/// `path.basename` of Node (`posix` or `win32` rules).
fn basename(p: &str, win: bool) -> &str {
    let trimmed = trim_trailing(p, win);
    match trimmed.rfind(|c| is_sep(c, win)) {
        Some(i) => &trimmed[i + 1..],
        None => trimmed,
    }
}

fn parent_dir(p: &str) -> String {
    dirname(p, is_windows_path(p))
}

/// Discovery, HEAD and operation state.
///
/// - `discover(path)`: `path` must be absolute; a file is resolved through its directory.
///   `NotFound` for a missing path, `NotARepository` outside a repository.
/// - `head(repo)`: rev-parse + symbolic-ref in the repository's worktree (git dir when bare).
/// - `operation_state(repo)`: read from the state files of `repo.git_dir` (no process).
/// - `init(path, opts)`: `git init`; the only method of this port that writes.
pub(crate) struct DiscoveryCli {
    ctx: Arc<ReadContext>,
}

impl DiscoveryCli {
    pub(crate) fn new(ctx: Arc<ReadContext>) -> Self {
        Self { ctx }
    }

    async fn discover_impl(&self, path: &Path, opts: &CallOptions) -> Result<RepositoryInfo> {
        aborted_result(opts)?;
        let text = path.to_string_lossy();
        if text.is_empty() || text.contains('\0') || !is_absolute_path(&text) {
            return Err(read_engine_error!(
                ErrorCode::InvalidArgument,
                "discover.path",
                "A repository path must be an absolute path."
            ));
        }
        let Some(st) = self.ctx.fs.stat(path, opts).await? else {
            return Err(read_engine_error!(
                ErrorCode::NotFound,
                "discover.missing",
                "The path {path} does not exist.",
                path = text.as_ref()
            ));
        };
        // The cwd stays the original `Path` (a directory that is not valid UTF-8 is still
        // reachable); the parser gets the lossy text, as every path of `RepositoryInfo` is.
        let (cwd, dir) = if st.kind == FileKind::Directory {
            (path.to_path_buf(), text.into_owned())
        } else {
            let dir = parent_dir(&text);
            // Text rules (Node's, Windows ones for a Windows path on any host) when the path is
            // UTF-8; `Path::parent` keeps a non-UTF-8 parent intact.
            let cwd = match path.to_str() {
                Some(_) => PathBuf::from(&dir),
                None => path
                    .parent()
                    .map_or_else(|| path.to_path_buf(), Path::to_path_buf),
            };
            (cwd, dir)
        };
        Ok(self.probe(cwd, &dir, opts, None).await?.info)
    }

    async fn head_impl(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<HeadState> {
        let dir = repo.worktree.as_ref().unwrap_or(&repo.git_dir);
        Ok(self
            .probe(PathBuf::from(dir.as_str()), dir.as_str(), opts, Some(repo))
            .await?
            .head)
    }

    async fn init_impl(
        &self,
        path: &Path,
        init: &InitOptions,
        opts: &CallOptions,
    ) -> Result<RepositoryInfo> {
        aborted_result(opts)?;
        let invalid_path = || {
            read_engine_error!(
                ErrorCode::InvalidArgument,
                "init.path",
                "A repository path must be absolute."
            )
        };
        let Some(text) = path.to_str() else {
            return Err(invalid_path());
        };
        if text.is_empty() || text.contains('\0') || !is_absolute_path(text) {
            return Err(invalid_path());
        }
        let mut b = write_command(&self.ctx, None).sub("init").flag("--quiet");
        if init.bare {
            b = b.flag("--bare");
        }
        if let Some(branch) = &init.initial_branch {
            if RefName::parse(&format!("refs/heads/{branch}")).is_err() || branch.starts_with('-') {
                return Err(read_engine_error!(
                    ErrorCode::InvalidArgument,
                    "init.branch",
                    "The branch name \"{name}\" is not valid.",
                    name = branch.as_str()
                ));
            }
            b = b.opt("--initial-branch", branch);
        }
        if let Some(format) = init.object_format {
            b = b.opt("--object-format", format.as_str());
        }
        run_git(&self.ctx, &b.arg(text), opts).await?;
        self.discover_impl(path, opts).await
    }

    /// rev-parse (exit 1 for an unborn HEAD) and symbolic-ref (exit 1 when detached) in `cwd`,
    /// whose text form (lossy for a path that is not valid UTF-8) is `dir`.
    async fn probe(
        &self,
        mut cwd: PathBuf,
        dir: &str,
        opts: &CallOptions,
        repo: Option<&RepositoryInfo>,
    ) -> Result<DiscoveredRepository> {
        let ctx = &self.ctx;
        let head = head_rev()?;
        let mut dir = dir.to_owned();
        // A discovery inside a `.git` directory is redone once from the worktree owning it.
        for _ in 0..4 {
            let mut rev_parse = read_command(ctx, repo).sub("rev-parse");
            for f in rev_parse_flags() {
                rev_parse = rev_parse.flag(f);
            }
            let facts_cmd = rev_parse.rev(&head).cwd(cwd.clone()).expect_exit(&[0, 1]);
            let symbolic_cmd = read_command(ctx, repo)
                .sub("symbolic-ref")
                .flag("-q")
                .rev(&head)
                .cwd(cwd.clone())
                .expect_exit(&[0, 1]);
            let (facts, symbolic) = zip(
                run_git(ctx, &facts_cmd, opts),
                run_git(ctx, &symbolic_cmd, opts),
            )
            .await;
            let facts = facts?;
            let symbolic = symbolic?;
            if let Some(top) = worktree_of_git_dir(&facts.stdout, &dir) {
                // The worktree is an ancestor of the `.git` directory discovery ran in: keep its
                // original form when one matches (git printed the bytes, `top` is lossy).
                cwd = cwd
                    .ancestors()
                    .find(|a| a.to_string_lossy() == top.as_str())
                    .map_or_else(|| PathBuf::from(&top), Path::to_path_buf);
                dir = top;
                continue;
            }
            return RevParseParser::new().parse_all(&facts.stdout, &dir, &symbolic.stdout);
        }
        Err(read_engine_error!(
            ErrorCode::ParseError,
            "discover.loop",
            "The repository could not be located from {path}.",
            path = dir.as_str()
        ))
    }
}

/// Discovery that ran inside the `.git` directory of a non-bare repository (not in a work tree,
/// not bare) is redone from the worktree that owns it: the parent of a common dir named `.git`.
/// `None` in every other case (including when already redone from there).
fn worktree_of_git_dir(stdout: &[u8], dir: &str) -> Option<String> {
    let text = decode_text(stdout);
    let l = lines(&text);
    let common_dir = l.get(1).copied().unwrap_or_default();
    if l.get(2).copied() != Some("false") || l.get(5).copied() != Some("false") {
        return None;
    }
    let win = is_windows_path(common_dir);
    if basename(common_dir, win) != ".git" {
        return None;
    }
    let top = dirname(common_dir, win);
    (top != dir).then_some(top)
}

impl RepositoryDiscoveryPort for DiscoveryCli {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        Box::pin(self.discover_impl(path, opts))
    }

    fn head<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        Box::pin(self.head_impl(repo, opts))
    }

    fn operation_state<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryOperationState>> {
        Box::pin(async move {
            aborted_result(opts)?;
            read_operation_state(&self.ctx.fs, repo, opts).await
        })
    }

    fn init<'a>(
        &'a self,
        path: &'a Path,
        init: &'a InitOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        Box::pin(self.init_impl(path, init, opts))
    }
}

#[cfg(test)]
mod path_tests {
    use super::{basename, dirname};

    #[test]
    fn dirname_and_basename_follow_node_rules() {
        assert_eq!(dirname("/repo/README.md", false), "/repo");
        assert_eq!(dirname("/x", false), "/");
        assert_eq!(dirname("/a/b/", false), "/a");
        assert_eq!(dirname("C:\\work\\repo\\file.txt", true), "C:\\work\\repo");
        assert_eq!(dirname("C:\\file", true), "C:\\");
        assert_eq!(dirname("C:/work/repo/.git", true), "C:/work/repo");
        assert_eq!(basename("/repo/.git", false), ".git");
        assert_eq!(basename("C:/work/repo/.git", true), ".git");
        assert_eq!(dirname("relative", false), ".");
    }
}
