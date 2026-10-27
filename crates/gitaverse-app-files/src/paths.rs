//! Path handling of the working-file service (port of `files/paths.ts`): native or absolute
//! input becomes a repository-relative path, anything that could reach outside the worktree or
//! into git's own directories is refused, and symbolic links are resolved before any read or
//! write.

use std::path::Path;

use gitaverse_domain::{ParseRepoRelativePathOptions, RepoPath, RepoRelativePath};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Result};
use gitaverse_ports::{FileKind, FileSystemPort};

use crate::support::files_error;

/// A path inside a worktree (TS `WorktreePath`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreePath {
    /// The worktree root.
    pub root: RepoPath,
    /// Repository-relative, forward slashes.
    pub rel: RepoRelativePath,
    /// Native absolute path (the root's own separator style).
    pub abs: RepoPath,
    /// Whether the worktree root is a Windows path (case-insensitive names, `\`).
    pub windows: bool,
}

impl WorktreePath {
    /// [`abs`](Self::abs) as a `Path` for the file system port.
    pub fn abs_path(&self) -> &Path {
        Path::new(self.abs.as_str())
    }
}

/// `^[A-Za-z]:[\\/]` or a leading `\\`.
fn is_windows_root(p: &str) -> bool {
    let b = p.as_bytes();
    let drive = b.len() >= 3
        && b.first().is_some_and(u8::is_ascii_alphabetic)
        && b.get(1) == Some(&b':')
        && matches!(b.get(2), Some(b'\\' | b'/'));
    drive || p.starts_with("\\\\")
}

fn is_absolute_input(p: &str) -> bool {
    p.starts_with('/') || is_windows_root(p)
}

/// `.git` in any spelling git itself treats as its directory (NTFS short name, trailing dots).
fn is_git_dir_name(segment: &str) -> bool {
    let s = segment.trim_end_matches(['.', ' ']).to_lowercase();
    s == ".git" || s == "git~1"
}

/// `^(con|prn|aux|nul|com[0-9]|lpt[0-9])(\..*)?$` (case-insensitive).
fn windows_reserved(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    let stem = lower.split_once('.').map_or(lower.as_str(), |(s, _)| s);
    match stem {
        "con" | "prn" | "aux" | "nul" => true,
        _ => {
            let b = stem.as_bytes();
            b.len() == 4
                && (stem.starts_with("com") || stem.starts_with("lpt"))
                && b.get(3).is_some_and(u8::is_ascii_digit)
        }
    }
}

/// `[<>:"|?*\u0000-\u001f]`, a trailing dot or space, or a reserved device name.
fn windows_problem(segment: &str) -> bool {
    segment.chars().any(|c| {
        matches!(
            c,
            '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\u{0}'..='\u{1f}'
        )
    }) || segment.ends_with(['.', ' '])
        || windows_reserved(segment)
}

fn path_error(key: &'static str, fallback: &'static str, input: &str) -> AppError {
    files_error(ErrorCode::InvalidArgument, key, fallback).with_detail("path", input)
}

fn outside(input: &str) -> AppError {
    path_error(
        "files.path.outside",
        "The path is outside the worktree.",
        input,
    )
}

fn invalid(input: &str) -> AppError {
    path_error(
        "files.path.invalid",
        "Not a path inside the worktree.",
        input,
    )
}

/// The rest of `s` after the prefix `base`, compared case-insensitively on Windows.
fn strip_base<'s>(s: &'s str, base: &str, windows: bool) -> Option<&'s str> {
    if !windows {
        return s.strip_prefix(base);
    }
    let mut rest = s.char_indices();
    for b in base.chars() {
        let (_, c) = rest.next()?;
        if !c.to_lowercase().eq(b.to_lowercase()) {
            return None;
        }
    }
    Some(rest.next().map_or("", |(i, _)| &s[i..]))
}

/// Resolves `input` (relative, native absolute, or with Windows separators on a Windows
/// worktree) to a file path inside `root` (TS `resolveWorktreePath`; exported as
/// `resolveWorkingFilePath`).
///
/// # Errors
///
/// `PreconditionFailed` (`files.bareRepository`) without a worktree; `InvalidArgument` for an
/// empty path, NUL, `..` segments, absolute paths outside the worktree, the worktree itself, a
/// trailing separator (a directory), any `.git` segment, and (on Windows worktrees) names
/// Windows cannot hold.
pub fn resolve_worktree_path(root: Option<&RepoPath>, input: &str) -> Result<WorktreePath> {
    let Some(root) = root else {
        return Err(files_error(
            ErrorCode::PreconditionFailed,
            "files.bareRepository",
            "The repository has no worktree.",
        ));
    };
    let windows = is_windows_root(root.as_str());
    let converted = if windows {
        input.replace('\\', "/")
    } else {
        input.to_owned()
    };
    let mut s = converted.as_str();
    if s.is_empty() || input.contains('\0') {
        return Err(invalid(input));
    }
    if is_absolute_input(s) || (windows && is_absolute_input(input)) {
        let unified = if windows {
            root.as_str().replace('\\', "/")
        } else {
            root.as_str().to_owned()
        };
        let base = unified.trim_end_matches('/');
        let Some(rest) = strip_base(s, base, windows) else {
            return Err(outside(input));
        };
        if !rest.is_empty() && !rest.starts_with('/') {
            return Err(outside(input));
        }
        s = rest.trim_start_matches('/');
    }
    if s.ends_with('/') {
        return Err(path_error(
            "files.path.directory",
            "The path names a directory.",
            input,
        ));
    }
    let rel = RepoRelativePath::parse_with(
        s,
        ParseRepoRelativePathOptions {
            windows,
            nfc: false,
        },
    )
    .map_err(|_| invalid(input))?;
    let segments: Vec<&str> = rel.as_str().split('/').collect();
    if segments.iter().any(|s| is_git_dir_name(s)) {
        return Err(path_error(
            "files.path.gitDir",
            "Files inside .git cannot be accessed.",
            input,
        ));
    }
    if windows && segments.iter().any(|s| windows_problem(s)) {
        return Err(path_error(
            "files.path.windowsName",
            "The name is not valid on Windows.",
            input,
        ));
    }
    Ok(WorktreePath {
        root: root.clone(),
        abs: root.join(&rel),
        rel,
        windows,
    })
}

fn last_separator(path: &str) -> Option<usize> {
    path.rfind(['/', '\\'])
}

/// The parent directory of a native path (`/a` for `/a/b`, `/` for `/a`).
fn parent_of(path: &str) -> &str {
    match last_separator(path) {
        None => "",
        Some(0) => &path[..1],
        Some(cut) => &path[..cut],
    }
}

/// The final component of a native path.
fn base_of(path: &str) -> &str {
    last_separator(path).map_or(path, |cut| &path[cut + 1..])
}

fn normalize_for_compare(p: &str, windows: bool) -> String {
    let unified = if windows {
        p.replace('\\', "/").to_lowercase()
    } else {
        p.to_owned()
    };
    if unified.chars().count() > 1 {
        unified.trim_end_matches('/').to_owned()
    } else {
        unified
    }
}

fn is_within(real: &str, root_real: &str, windows: bool) -> bool {
    let r = normalize_for_compare(real, windows);
    let root = normalize_for_compare(root_real, windows);
    if r == root {
        return true;
    }
    if root.ends_with('/') {
        r.starts_with(&root)
    } else {
        r.starts_with(&format!("{root}/"))
    }
}

fn escapes(p: &WorktreePath) -> AppError {
    path_error(
        "files.path.escape",
        "The path leads outside the worktree.",
        p.rel.as_str(),
    )
}

fn join_real(dir: &str, name: &str) -> String {
    if dir.ends_with(['/', '\\']) {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// What [`locate`] found at the path (TS `Located`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    /// The path exists (after following links).
    pub exists: bool,
    /// The final component is a symbolic link (to somewhere inside the worktree).
    pub symlink: bool,
    /// Directories missing between the worktree and the file, outermost first (repo-relative).
    pub missing_dirs: Vec<String>,
}

async fn realpath(fs: &dyn FileSystemPort, path: &str, o: &CallOptions) -> Result<String> {
    let real = fs.realpath(Path::new(path), o).await?;
    Ok(real.to_string_lossy().into_owned())
}

/// Checks that the file (or, when it does not exist, its closest existing ancestor) resolves
/// inside the worktree once symbolic links are followed, and reports whether the final
/// component is a link and which directories are missing (TS `locate`).
///
/// Races (a link swapped between this check and the access) are not closed here: the check runs
/// inside the repository write lock, and a process that can swap links in the worktree can
/// change the file itself.
///
/// # Errors
///
/// `InvalidArgument` (`files.path.escape`) when the target resolves outside; the file
/// system's errors (`Io`, `Cancelled`).
pub async fn locate(fs: &dyn FileSystemPort, p: &WorktreePath, o: &CallOptions) -> Result<Located> {
    let root_real = realpath(fs, p.root.as_str(), o).await?;
    match realpath(fs, p.abs.as_str(), o).await {
        Ok(real) => {
            if !is_within(&real, &root_real, p.windows) {
                return Err(escapes(p));
            }
            let parent_real = realpath(fs, parent_of(p.abs.as_str()), o).await?;
            let direct = join_real(&parent_real, base_of(p.abs.as_str()));
            let exact = normalize_for_compare(&direct, p.windows)
                == normalize_for_compare(&real, p.windows);
            // A case-only difference is either a case-insensitive file system answering with the
            // on-disk spelling, or (case-sensitive) a link such as `readme.md -> README.md`: the
            // directory listing tells them apart.
            let symlink = !exact
                && (direct.to_lowercase() != real.to_lowercase() || is_link_entry(fs, p, o).await);
            Ok(Located {
                exists: true,
                symlink,
                missing_dirs: Vec::new(),
            })
        }
        Err(e) if e.code() != ErrorCode::NotFound => Err(e),
        Err(_) => {
            // Missing target (or a dangling link): walk up to the closest existing ancestor.
            // The worktree root itself exists (its realpath succeeded above) and is inside
            // itself.
            let segments: Vec<&str> = p.rel.as_str().split('/').collect();
            let parent_index = segments.len() - 1;
            let mut missing: Vec<String> = Vec::new();
            let mut found = 0;
            for k in (1..=parent_index).rev() {
                let rel = segments[..k].join("/");
                // A prefix of a validated relative path is a valid relative path.
                let dir = RepoRelativePath::parse(&rel)
                    .map(|r| p.root.join(&r))
                    .map_err(|e| AppError::internal(e.message().fallback.as_ref()))?;
                let st = fs.stat(Path::new(dir.as_str()), o).await?;
                if st.is_none() {
                    missing.insert(0, rel);
                    continue;
                }
                let dir_real = realpath(fs, dir.as_str(), o).await?;
                if !is_within(&dir_real, &root_real, p.windows) {
                    return Err(escapes(p));
                }
                found = k;
                break;
            }
            // A dangling symbolic link as the final component is neither a file nor free to
            // create.
            if found == parent_index && is_link_entry(fs, p, o).await {
                return Err(escapes(p));
            }
            Ok(Located {
                exists: false,
                symlink: false,
                missing_dirs: missing,
            })
        }
    }
}

/// True when the final component is listed in its directory as a symbolic link (for a missing
/// target: a link `stat` cannot follow).
async fn is_link_entry(fs: &dyn FileSystemPort, p: &WorktreePath, o: &CallOptions) -> bool {
    let Ok(entries) = fs.read_dir(Path::new(parent_of(p.abs.as_str())), o).await else {
        return false;
    };
    let name = base_of(p.abs.as_str());
    entries.iter().any(|e| {
        let entry = e.name.to_string_lossy();
        e.kind == FileKind::Symlink
            && if p.windows {
                entry.to_lowercase() == name.to_lowercase()
            } else {
                entry == name
            }
    })
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
