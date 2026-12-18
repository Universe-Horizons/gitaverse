//! Paths: the folder an architecture belongs to, the repository-relative paths the service is
//! asked about, and the rule that every write and every excerpt stays inside the folder.
//!
//! Checks on the text of a path are not enough: `docs`, `.gitaverse` or the file itself may be a
//! symbolic link that points elsewhere. So the real path of the target's parent folder must be
//! the folder's real path or below it, and the target itself must not be a symbolic link.

use std::path::{Path, PathBuf};

use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{FileKind, FileSystemPort};

/// The message key of a path that leaves the folder.
pub(crate) const OUTSIDE_FOLDER: &str = "architecture.outsideFolder";

/// A folder the service works in: the path as given and its real path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Root {
    /// The absolute path the caller gave.
    pub(crate) path: PathBuf,
    /// Its real path (symbolic links resolved).
    pub(crate) real: PathBuf,
}

impl Root {
    /// The native path of the repository-relative `rel` (already validated).
    pub(crate) fn join(&self, rel: &str) -> PathBuf {
        let mut out = self.path.clone();
        for segment in rel.split('/') {
            out.push(segment);
        }
        out
    }

    /// The folder's own name, when it has one.
    pub(crate) fn name(&self) -> Option<String> {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    }
}

/// `InvalidArgument` with `key`, naming `path`.
pub(crate) fn invalid(key: &'static str, fallback: &'static str, path: &str) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(key, fallback).with_param("path", path.to_owned()),
    )
}

/// The refusal of a path outside the folder or behind a symbolic link.
pub(crate) fn outside(rel: &str) -> AppError {
    invalid(
        OUTSIDE_FOLDER,
        "{path} is outside the folder, or behind a symbolic link.",
        rel,
    )
}

/// Checks that `root` is an absolute path to an existing folder and answers it with its real
/// path.
///
/// # Errors
///
/// `InvalidArgument` for a relative path or a path that is not a folder; `NotFound` for a
/// folder that does not exist; `Cancelled`; the file system's errors.
pub(crate) async fn check_root(
    fs: &dyn FileSystemPort,
    root: &str,
    opts: &CallOptions,
) -> Result<Root> {
    let path = Path::new(root);
    if root.is_empty() || !path.is_absolute() {
        return Err(invalid(
            "architecture.rootNotAbsolute",
            "The folder {path} is not an absolute path.",
            root,
        ));
    }
    opts.cancel.check()?;
    match fs.stat(path, opts).await? {
        None => {
            return Err(AppError::new(
                ErrorCode::NotFound,
                Message::new(
                    "architecture.rootMissing",
                    "The folder {path} does not exist.",
                )
                .with_param("path", root.to_owned()),
            ));
        }
        Some(stat) if stat.kind != FileKind::Directory => {
            return Err(invalid(
                "architecture.rootNotFolder",
                "{path} is not a folder.",
                root,
            ));
        }
        Some(_) => {}
    }
    let real = fs.realpath(path, opts).await?;
    Ok(Root {
        path: path.to_path_buf(),
        real,
    })
}

/// Checks the text of a repository-relative path: not empty, not absolute, `/` separators, no
/// empty, `.` or `..` segment, no backslash and no drive letter.
///
/// # Errors
///
/// `InvalidArgument` (`architecture.invalidPath`).
pub(crate) fn check_relative(rel: &str) -> Result<()> {
    let bad = rel.is_empty()
        || rel.starts_with('/')
        || rel.contains('\\')
        || rel.contains(':')
        || rel.contains('\0')
        || rel
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..");
    if bad {
        return Err(invalid(
            "architecture.invalidPath",
            "{path} is not a path inside the folder.",
            rel,
        ));
    }
    Ok(())
}

/// Checks a document path an export may write: a repository-relative path that ends in `.md`.
///
/// # Errors
///
/// `InvalidArgument` (`architecture.invalidPath`, `architecture.export.notMarkdown`).
pub(crate) fn check_document_path(rel: &str) -> Result<()> {
    check_relative(rel)?;
    if !rel.to_ascii_lowercase().ends_with(".md") {
        return Err(invalid(
            "architecture.export.notMarkdown",
            "{path} is not a Markdown file (.md).",
            rel,
        ));
    }
    Ok(())
}

/// Checks that the repository-relative `rel` (already validated) stays inside `root`: the real
/// path of the nearest existing folder on the way to the target's parent is the folder's real
/// path or below it, and the target, when it exists, is not a symbolic link.
///
/// # Errors
///
/// `InvalidArgument` (`architecture.outsideFolder`) when it does not; `Cancelled`; the file
/// system's errors.
pub(crate) async fn ensure_inside(
    fs: &dyn FileSystemPort,
    root: &Root,
    rel: &str,
    opts: &CallOptions,
) -> Result<()> {
    let target = root.join(rel);
    let Some(parent) = target.parent() else {
        return Err(outside(rel));
    };
    // The nearest folder that exists, between the target's parent and the root.
    let mut dir = parent.to_path_buf();
    let parent_exists = loop {
        opts.cancel.check()?;
        if fs.stat(&dir, opts).await?.is_some() {
            break dir == parent;
        }
        if dir == root.path || !dir.pop() {
            return Err(outside(rel));
        }
    };
    let real = match fs.realpath(&dir, opts).await {
        Ok(real) => real,
        Err(e) if e.code() == ErrorCode::NotFound => return Err(outside(rel)),
        Err(e) => return Err(e),
    };
    if !real.starts_with(&root.real) {
        return Err(outside(rel));
    }
    if !parent_exists {
        return Ok(());
    }
    let Some(name) = target.file_name() else {
        return Err(outside(rel));
    };
    let linked = fs
        .read_dir(parent, opts)
        .await?
        .into_iter()
        .any(|e| e.name == name && e.kind == FileKind::Symlink);
    if linked {
        return Err(outside(rel));
    }
    Ok(())
}

/// True when the first 8 KiB of `bytes` hold a NUL byte.
pub(crate) fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8 * 1024).any(|b| *b == 0)
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
