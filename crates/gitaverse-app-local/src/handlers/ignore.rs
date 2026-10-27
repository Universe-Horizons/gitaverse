//! Ignore management (F-051): add a pattern to the root `.gitignore`, a nested `.gitignore` or
//! `.git/info/exclude` (existing lines and line endings are preserved), and stop tracking files.
//! Undo writes the captured file content back (refusing when the file changed since). Port of
//! `local/handlers/ignore.ts`.

use std::path::Path;
use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, CommandContext, CommandHandler, ParamIssue, RefsTouched, RepoSnapshot,
    Warning,
};
use gitaverse_domain::{ChangeArea, RepoPath, RepoRelativePath, RepositoryInfo};
use gitaverse_kernel::{BoxFuture, ErrorCode, Message, Result};
use gitaverse_ports::{FileSystemPort, Pathspec, RemoveOptions};

use crate::support::{
    Issues, js_trim, js_trim_end, local_error, local_fail, must, path_list, undo_conflict,
};
use crate::types::{IgnoreAddParams, IgnoreAddResult, IgnoreFile, StopTrackingParams};

/// Where an ignore line goes (TS `IgnoreTarget`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoreTarget {
    /// Directory holding the file (created when missing).
    pub dir: RepoPath,
    /// The file itself.
    pub file: RepoPath,
    /// What the result reports: repository-relative, or `info/exclude` (relative to the git
    /// dir).
    pub display: String,
    /// The line to add.
    pub line: String,
    /// For a nested target, the directory relative to the worktree (`/`-separated).
    pub rel_dir: Option<String>,
}

fn rel(s: &str) -> Result<RepoRelativePath> {
    must(RepoRelativePath::parse(s))
}

fn has_glob(s: &str) -> bool {
    s.contains(['*', '?', '[', ']', '\\'])
}

/// Resolves `p` to a file and a line. `Nested` puts `dir/name` into `dir/.gitignore` as the
/// anchored `/name` (a pattern without a directory goes to the root file).
///
/// # Errors
///
/// `PreconditionFailed` (`local.bareRepository`) without a worktree (except for `Exclude`);
/// `InvalidArgument` (`local.ignore.nestedPattern`) for a nested pattern whose directory is not
/// a plain path (or a negated pattern).
pub fn ignore_target(info: &RepositoryInfo, p: &IgnoreAddParams) -> Result<IgnoreTarget> {
    if p.file == IgnoreFile::Exclude {
        return Ok(IgnoreTarget {
            dir: info.common_dir.join(&rel("info")?),
            file: info.common_dir.join(&rel("info/exclude")?),
            display: "info/exclude".to_owned(),
            line: p.pattern.clone(),
            rel_dir: None,
        });
    }
    let Some(root) = &info.worktree else {
        return local_fail(
            ErrorCode::PreconditionFailed,
            "local.bareRepository",
            "The repository has no worktree.",
        );
    };
    let at_root = |line: &str| -> Result<IgnoreTarget> {
        Ok(IgnoreTarget {
            dir: root.clone(),
            file: root.join(&rel(".gitignore")?),
            display: ".gitignore".to_owned(),
            line: line.to_owned(),
            rel_dir: None,
        })
    };
    if p.file == IgnoreFile::Root {
        return at_root(&p.pattern);
    }
    let is_dir = p.pattern.ends_with('/');
    let bare = p.pattern.trim_start_matches('/').trim_end_matches('/');
    let Some(slash) = bare.rfind('/') else {
        return at_root(&p.pattern);
    };
    let dir = &bare[..slash];
    let name = &bare[slash + 1..];
    let dir_rel = RepoRelativePath::parse(dir);
    let dir_rel = match dir_rel {
        Ok(d) if !has_glob(dir) && !p.pattern.starts_with('!') => d,
        _ => {
            return Err(local_error(
                ErrorCode::InvalidArgument,
                "local.ignore.nestedPattern",
                "A nested pattern needs a plain directory path.",
            )
            .with_detail("pattern", p.pattern.as_str()));
        }
    };
    Ok(IgnoreTarget {
        dir: root.join(&dir_rel),
        file: root.join(&rel(&format!("{dir}/.gitignore"))?),
        display: format!("{dir}/.gitignore"),
        line: format!("/{name}{}", if is_dir { "/" } else { "" }),
        rel_dir: Some(dir.to_owned()),
    })
}

fn is_within(real: &str, root_real: &str) -> bool {
    if real == root_real {
        return true;
    }
    if root_real.ends_with(['/', '\\']) {
        return real.starts_with(root_real);
    }
    real.starts_with(&format!("{root_real}/")) || real.starts_with(&format!("{root_real}\\"))
}

fn as_path(p: &RepoPath) -> &Path {
    Path::new(p.as_str())
}

/// For a nested target: the closest existing directory on the way to `t.dir` must resolve
/// inside the worktree, so a symlinked directory cannot redirect the write outside it (git does
/// not read `.gitignore` files behind a symlink anyway).
async fn check_inside_worktree(
    fs: &dyn FileSystemPort,
    ctx: &CommandContext,
    t: &IgnoreTarget,
) -> Result<()> {
    let (Some(rel_dir), Some(root)) = (&t.rel_dir, &ctx.info().worktree) else {
        return Ok(());
    };
    let o = ctx.call_options();
    let root_real = fs.realpath(as_path(root), &o).await?;
    let root_real = root_real.to_string_lossy();
    let parts: Vec<&str> = rel_dir.split('/').collect();
    for k in (1..=parts.len()).rev() {
        let r = RepoRelativePath::parse(&parts[..k].join("/"))?;
        let candidate = root.join(&r);
        if fs.stat(as_path(&candidate), &o).await?.is_none() {
            continue;
        }
        let real = fs.realpath(as_path(&candidate), &o).await?;
        if !is_within(&real.to_string_lossy(), &root_real) {
            return Err(local_error(
                ErrorCode::InvalidArgument,
                "local.ignore.outsideWorktree",
                "The directory {dir} leads outside the worktree.",
            )
            .with_detail("dir", t.display.as_str()));
        }
        return Ok(());
    }
    Ok(())
}

/// `content` with `line` appended (same line endings), or `None` when it is already there.
pub fn append_ignore_line(content: Option<&str>, line: &str) -> Option<String> {
    let existing = content.unwrap_or("");
    if existing
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .any(|l| js_trim_end(l) == line)
    {
        return None;
    }
    let eol = if existing.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let base = if existing.is_empty() || existing.ends_with('\n') {
        existing.to_owned()
    } else {
        format!("{existing}{eol}")
    };
    Some(format!("{base}{line}{eol}"))
}

async fn read_optional(
    fs: &dyn FileSystemPort,
    file: &RepoPath,
    ctx: &CommandContext,
) -> Result<Option<String>> {
    match fs.read_text(as_path(file), &ctx.call_options()).await {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

async fn write_optional(
    fs: &dyn FileSystemPort,
    t: &IgnoreTarget,
    content: Option<&str>,
    ctx: &CommandContext,
) -> Result<()> {
    let o = ctx.call_options();
    let Some(content) = content else {
        return fs
            .remove(as_path(&t.file), &RemoveOptions { recursive: false }, &o)
            .await;
    };
    fs.mkdirp(as_path(&t.dir), &o).await?;
    fs.write_file_atomic(as_path(&t.file), content.as_bytes(), &o)
        .await
}

/// Replaces `expected` by `next`, refusing when the file holds something else now.
async fn swap_content(
    fs: &dyn FileSystemPort,
    ctx: &CommandContext,
    p: &IgnoreAddParams,
    expected: Option<&str>,
    next: Option<&str>,
) -> Result<()> {
    let t = ignore_target(ctx.info(), p)?;
    let now = read_optional(fs, &t.file, ctx).await?;
    if now.as_deref() != expected {
        return Err(undo_conflict("file").with_detail("file", t.display.as_str()));
    }
    write_optional(fs, &t, next, ctx).await
}

/// The `ignore.add` handler (a function of the file system port in TS).
pub(crate) struct IgnoreAddHandler {
    pub(crate) fs: Arc<dyn FileSystemPort>,
}

impl CommandHandler for IgnoreAddHandler {
    type Params = IgnoreAddParams;
    type Output = IgnoreAddResult;

    local_meta!("ignore.add");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &IgnoreAddParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        let s = &p.pattern;
        if i.length(s, 1, 4096, "pattern") {
            i.check(
                !s.contains(['\r', '\n', '\0']) && !js_trim(s).is_empty() && !s.starts_with('#'),
                "pattern",
                "one gitignore pattern",
            );
        }
        i.into_vec()
    }

    fn describe(&self, p: &IgnoreAddParams) -> Message {
        let file = match p.file {
            IgnoreFile::Root => "root",
            IgnoreFile::Nested => "nested",
            IgnoreFile::Exclude => "exclude",
        };
        Message::new("local.ignore.add.describe", format!("Ignore {}", p.pattern))
            .with_param("pattern", p.pattern.as_str())
            .with_param("file", file)
    }

    fn touches(&self, _p: &IgnoreAddParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Worktree]
    }

    fn refs_touched(&self, _p: &IgnoreAddParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &IgnoreAddParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a IgnoreAddParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let t = ignore_target(ctx.info(), p)?;
            check_inside_worktree(&*self.fs, ctx, &t).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a IgnoreAddParams,
    ) -> BoxFuture<'a, Result<IgnoreAddResult>> {
        Box::pin(async move {
            let t = ignore_target(ctx.info(), p)?;
            let previous = read_optional(&*self.fs, &t.file, ctx).await?;
            let Some(next) = append_ignore_line(previous.as_deref(), &t.line) else {
                return Ok(IgnoreAddResult {
                    file: t.display,
                    line: None,
                    content: previous.clone().unwrap_or_default(),
                    previous,
                });
            };
            write_optional(&*self.fs, &t, Some(&next), ctx).await?;
            Ok(IgnoreAddResult {
                file: t.display,
                line: Some(t.line),
                previous,
                content: next,
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a IgnoreAddParams,
        _snap: &'a RepoSnapshot,
        r: &'a IgnoreAddResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if r.line.is_none() {
                return Ok(());
            }
            swap_content(&*self.fs, ctx, p, Some(&r.content), r.previous.as_deref()).await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a IgnoreAddParams,
        _snap: &'a RepoSnapshot,
        r: &'a IgnoreAddResult,
    ) -> BoxFuture<'a, Result<IgnoreAddResult>> {
        Box::pin(async move {
            if r.line.is_some() {
                swap_content(&*self.fs, ctx, p, r.previous.as_deref(), Some(&r.content)).await?;
            }
            Ok(r.clone())
        })
    }
}

/// `ignore.stopTracking`: `git rm --cached` (the files stay); undo restores the index.
pub(crate) struct StopTrackingHandler;

impl CommandHandler for StopTrackingHandler {
    type Params = StopTrackingParams;
    type Output = ();

    local_meta!("ignore.stopTracking");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &StopTrackingParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.rel_paths(&p.paths, 1, usize::MAX, "paths");
        i.into_vec()
    }

    fn describe(&self, p: &StopTrackingParams) -> Message {
        Message::new(
            "local.ignore.stopTracking.describe",
            format!("Stop tracking {} file(s)", p.paths.len()),
        )
        .with_param("count", p.paths.len())
    }

    fn touches(&self, _p: &StopTrackingParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Index]
    }

    fn refs_touched(&self, _p: &StopTrackingParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &StopTrackingParams) -> Option<Vec<Pathspec>> {
        None
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StopTrackingParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            ctx.engine
                .working_tree
                .remove_from_index(ctx.info(), &path_list(&p.paths), &ctx.call_options())
                .await
        })
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_domain::{ObjectFormat, RepoId};
    use proptest::prelude::*;

    use super::*;

    fn info(worktree: Option<&str>) -> RepositoryInfo {
        RepositoryInfo {
            id: RepoId::parse("r").unwrap(),
            worktree: worktree.map(|w| RepoPath::parse(w).unwrap()),
            git_dir: RepoPath::parse("/repo/.git").unwrap(),
            common_dir: RepoPath::parse("/repo/.git").unwrap(),
            is_bare: worktree.is_none(),
            is_shallow: false,
            object_format: ObjectFormat::Sha1,
        }
    }

    fn params(pattern: &str, file: IgnoreFile) -> IgnoreAddParams {
        IgnoreAddParams {
            pattern: pattern.to_owned(),
            file,
        }
    }

    // pure.test.ts: ignore edits
    #[test]
    fn appends_a_line_keeping_existing_lines_and_line_endings() {
        assert_eq!(append_ignore_line(None, "*.log").unwrap(), "*.log\n");
        assert_eq!(append_ignore_line(Some(""), "*.log").unwrap(), "*.log\n");
        assert_eq!(
            append_ignore_line(Some("a\nb"), "*.log").unwrap(),
            "a\nb\n*.log\n"
        );
        assert_eq!(
            append_ignore_line(Some("a\r\nb\r\n"), "*.log").unwrap(),
            "a\r\nb\r\n*.log\r\n"
        );
        assert_eq!(append_ignore_line(Some("a\n*.log   \n"), "*.log"), None);
    }

    #[test]
    fn resolves_root_nested_and_exclude_targets() {
        let repo = info(Some("/repo"));
        let t = ignore_target(&repo, &params("x", IgnoreFile::Root)).unwrap();
        assert_eq!(
            (t.display.as_str(), t.line.as_str(), t.file.as_str()),
            (".gitignore", "x", "/repo/.gitignore")
        );
        let t = ignore_target(&repo, &params("src/gen/", IgnoreFile::Nested)).unwrap();
        assert_eq!(
            (
                t.display.as_str(),
                t.line.as_str(),
                t.file.as_str(),
                t.dir.as_str()
            ),
            (
                "src/.gitignore",
                "/gen/",
                "/repo/src/.gitignore",
                "/repo/src"
            )
        );
        let t = ignore_target(&repo, &params("/top/a b/c.tmp", IgnoreFile::Nested)).unwrap();
        assert_eq!(
            (t.display.as_str(), t.line.as_str()),
            ("top/a b/.gitignore", "/c.tmp")
        );
        let t = ignore_target(&repo, &params("plain.txt", IgnoreFile::Nested)).unwrap();
        assert_eq!(
            (t.display.as_str(), t.line.as_str()),
            (".gitignore", "plain.txt")
        );
        let t = ignore_target(&repo, &params("p", IgnoreFile::Exclude)).unwrap();
        assert_eq!(
            (t.display.as_str(), t.file.as_str()),
            ("info/exclude", "/repo/.git/info/exclude")
        );
        for bad in ["a*/b", "!keep/x"] {
            assert_eq!(
                ignore_target(&repo, &params(bad, IgnoreFile::Nested))
                    .unwrap_err()
                    .code(),
                ErrorCode::InvalidArgument
            );
        }
        let bare = info(None);
        assert_eq!(
            ignore_target(&bare, &params("x", IgnoreFile::Root))
                .unwrap_err()
                .code(),
            ErrorCode::PreconditionFailed
        );
        assert!(ignore_target(&bare, &params("x", IgnoreFile::Exclude)).is_ok());
    }

    fn content() -> impl Strategy<Value = Option<String>> {
        proptest::option::of(
            proptest::collection::vec("[a-z*./!#]{0,8}", 0..=6).prop_map(|ls| ls.join("\n")),
        )
    }

    proptest! {
        // pure.prop.test.ts: appendIgnoreLine properties
        #[test]
        fn keeps_the_old_content_as_a_prefix_ends_with_the_line_and_is_idempotent(
            old in content(),
            l in "[a-z*./][a-z*./]{0,7}",
        ) {
            match append_ignore_line(old.as_deref(), &l) {
                None => {
                    let old = old.unwrap_or_default();
                    prop_assert!(old.split('\n').map(js_trim_end).any(|x| x == l));
                }
                Some(next) => {
                    let old = old.unwrap_or_default();
                    prop_assert!(next.starts_with(&old));
                    let suffix = format!("{l}\n");
                    prop_assert!(next.ends_with(&suffix));
                    prop_assert_eq!(append_ignore_line(Some(&next), &l), None);
                }
            }
        }
    }
}
