//! The working-folder tree source: a breadth-first walk over [`FileSystemPort::read_dir`] and the
//! reading of the files `plan` chose, within the budgets of design.md §6.1.
//!
//! The walk never enters a folder that `gitaverse_arch_detect::skip_dir` names, one that holds a
//! [`CACHE_TAG`] file, or one git ignores; it neither follows nor reads a symbolic link; it skips
//! an entry that disappears while it runs. Unreadable folders and files are skipped and counted
//! in a [`Cut`]. `.env` files are reduced to their names before anything else sees them.

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_arch_detect::{CACHE_TAG, ReadPlan, env_names_only, skip_dir};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{FileKind, FileSystemPort};

use crate::model::{Cut, FileRole, SourceFile, TreeEntry, Wanted};
use crate::paths::is_binary;
use crate::records::{Phase, Progress};

/// The most directories a walk enters.
pub(crate) const MAX_DIRS: u64 = 20_000;

/// The most files a walk lists.
pub(crate) const MAX_FILES: u64 = 200_000;

/// How often (in files) the walk and the reading report their progress.
pub(crate) const PROGRESS_EVERY: u32 = 50;

/// The budgets of a walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    /// The most directories entered.
    pub(crate) max_dirs: u64,
    /// The most files listed.
    pub(crate) max_files: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_dirs: MAX_DIRS,
            max_files: MAX_FILES,
        }
    }
}

/// What a walk found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Walked {
    /// Every file, repository-relative, sorted by path (sizes unknown: the reading stats).
    pub(crate) tree: Vec<TreeEntry>,
    /// The walk's own cuts.
    pub(crate) cuts: Vec<Cut>,
}

/// A cut of `limit` saying `detail`.
pub(crate) fn cut(limit: &str, detail: String) -> Cut {
    Cut {
        limit: Arc::from(limit),
        detail: Arc::from(detail),
    }
}

/// "1 file" or "3 files".
fn count(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn child(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_owned()
    } else {
        format!("{rel}/{name}")
    }
}

/// Lists the files below `root` (see the module documentation). `ignored` holds the
/// root-relative folders git ignores, without a trailing `/`.
///
/// # Errors
///
/// `Cancelled` (checked per directory); the file system's errors for the root itself.
pub(crate) async fn walk(
    fs: &dyn FileSystemPort,
    root: &Path,
    ignored: &BTreeSet<String>,
    limits: Limits,
    progress: &(dyn Fn(Progress) + Send + Sync),
    opts: &CallOptions,
) -> Result<Walked> {
    let mut out = Walked::default();
    let mut queue: VecDeque<(PathBuf, String)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), String::new()));
    let (mut dirs, mut dirs_left, mut files_left, mut unreadable) = (0_u64, 0_u64, 0_u64, 0_u64);
    let mut reported = 0_usize;
    progress(Progress {
        phase: Phase::Listing,
        files: 0,
    });
    while let Some((dir, rel)) = queue.pop_front() {
        opts.cancel.check()?;
        if dirs >= limits.max_dirs {
            dirs_left += 1;
            continue;
        }
        dirs += 1;
        let entries = match fs.read_dir(&dir, opts).await {
            Ok(entries) => entries,
            Err(e) if rel.is_empty() => return Err(e),
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            // It disappeared while the walk ran.
            Err(e) if e.code() == ErrorCode::NotFound => continue,
            Err(e) => {
                tracing::debug!(path = %rel, code = %e.code(), "architecture: a folder cannot be read");
                unreadable += 1;
                continue;
            }
        };
        let mut entries: Vec<(String, FileKind)> = entries
            .into_iter()
            .filter_map(|e| e.name.into_string().ok().map(|name| (name, e.kind)))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let tagged = entries
            .iter()
            .any(|(name, kind)| name == CACHE_TAG && *kind == FileKind::File);
        if tagged && !rel.is_empty() {
            continue;
        }
        for (name, kind) in entries {
            match kind {
                FileKind::Directory => {
                    let path = child(&rel, &name);
                    if !skip_dir(&name) && !ignored.contains(&path) {
                        queue.push_back((dir.join(&name), path));
                    }
                }
                FileKind::File => {
                    if u64::try_from(out.tree.len()).unwrap_or(u64::MAX) >= limits.max_files {
                        files_left += 1;
                        continue;
                    }
                    out.tree.push(TreeEntry {
                        path: Arc::from(child(&rel, &name)),
                        size: None,
                    });
                }
                // A symbolic link is neither followed nor read; sockets and devices are no files.
                FileKind::Symlink | FileKind::Other => {}
            }
        }
        if out.tree.len() >= reported + PROGRESS_EVERY as usize {
            reported = out.tree.len();
            progress(Progress {
                phase: Phase::Listing,
                files: to_u32(reported),
            });
        }
    }
    out.tree.sort();
    progress(Progress {
        phase: Phase::Listing,
        files: to_u32(out.tree.len()),
    });
    if dirs_left > 0 {
        out.cuts.push(cut(
            "directories",
            format!(
                "{} directories is the limit ({} left out)",
                limits.max_dirs,
                count(dirs_left, "was", "were")
            ),
        ));
    }
    if files_left > 0 {
        out.cuts.push(cut(
            "files listed",
            format!(
                "{} files is the limit ({} left out)",
                limits.max_files,
                count(files_left, "file was", "files were")
            ),
        ));
    }
    if unreadable > 0 {
        out.cuts.push(cut(
            "unreadable directories",
            format!(
                "{} could not be read",
                count(unreadable, "directory", "directories")
            ),
        ));
    }
    Ok(out)
}

/// What the reading found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Read {
    /// The texts, `.env` files reduced to names.
    pub(crate) files: Vec<SourceFile>,
    /// What was not read, and why.
    pub(crate) cuts: Vec<Cut>,
}

/// What the reading of either tree source counts as it goes, and the cuts it adds: the files
/// over their size limit, those beyond the bytes in all, binary files and files that could not
/// be read. The working folder and a commit share it, so both say the same thing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    /// Files over their `max_bytes`.
    pub(crate) too_long: u64,
    /// Binary files.
    pub(crate) binary: u64,
    /// Files that could not be read.
    pub(crate) unreadable: u64,
    /// Files beyond the bytes in all.
    pub(crate) over_total: u64,
    /// The bytes kept so far.
    pub(crate) total: u64,
}

impl Tally {
    /// True (and counted) when a file of `size` bytes does not fit in `max_total_bytes`, or an
    /// earlier one did not: the files after a cut are left out too, as `plan` does.
    pub(crate) fn over(&mut self, size: u64, max_total_bytes: u64) -> bool {
        if self.over_total > 0 || self.total.saturating_add(size) > max_total_bytes {
            self.over_total += 1;
            return true;
        }
        false
    }

    /// Keeps `bytes` as the text of `w` in `out` unless they are binary (counted): decoded
    /// lossily, and passed through [`env_names_only`] for a file of role
    /// [`FileRole::EnvNames`] before it is stored. Answers whether it was kept.
    pub(crate) fn keep(&mut self, w: &Wanted, bytes: &[u8], out: &mut Vec<SourceFile>) -> bool {
        if is_binary(bytes) {
            self.binary += 1;
            return false;
        }
        self.total = self
            .total
            .saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        let text = String::from_utf8_lossy(bytes);
        let text = if w.role == FileRole::EnvNames {
            env_names_only(&text)
        } else {
            text.into_owned()
        };
        out.push(SourceFile {
            path: Arc::clone(&w.path),
            role: w.role,
            text: Arc::from(text),
        });
        true
    }

    /// The cuts of what was counted.
    pub(crate) fn cuts(&self, max_total_bytes: u64) -> Vec<Cut> {
        let mut cuts = Vec::new();
        if self.too_long > 0 {
            cuts.push(cut(
                "bytes per file",
                format!(
                    "{} over the size limit",
                    count(self.too_long, "file was", "files were")
                ),
            ));
        }
        if self.over_total > 0 {
            cuts.push(cut(
                "bytes in all",
                format!(
                    "{max_total_bytes} bytes is the limit ({} left out)",
                    count(self.over_total, "file was", "files were")
                ),
            ));
        }
        if self.binary > 0 {
            cuts.push(cut(
                "binary files",
                format!(
                    "{} binary and not read",
                    count(self.binary, "file was", "files were")
                ),
            ));
        }
        if self.unreadable > 0 {
            cuts.push(cut(
                "unreadable files",
                format!(
                    "{} could not be read",
                    count(self.unreadable, "file", "files")
                ),
            ));
        }
        cuts
    }
}

/// Reports the files read every [`PROGRESS_EVERY`] files (`read` files are kept so far).
pub(crate) fn report_reading(read: usize, progress: &(dyn Fn(Progress) + Send + Sync)) {
    if read.is_multiple_of(PROGRESS_EVERY as usize) {
        progress(Progress {
            phase: Phase::Reading,
            files: to_u32(read),
        });
    }
}

/// Reports the files read when the reading ends.
pub(crate) fn report_read(read: usize, progress: &(dyn Fn(Progress) + Send + Sync)) {
    progress(Progress {
        phase: Phase::Reading,
        files: to_u32(read),
    });
}

/// Reads the files of `plan` below `root`: each is stat-ed first and skipped when it is larger
/// than its `max_bytes`, binary content (a NUL byte in the first 8 KiB) is skipped, the rest is
/// decoded lossily, and a file of role [`FileRole::EnvNames`] passes through
/// [`env_names_only`] before it is stored. A file that disappeared is skipped; one that cannot
/// be read is skipped and counted. The bytes in all stay within `max_total_bytes`.
///
/// # Errors
///
/// `Cancelled` (checked per file).
pub(crate) async fn read(
    fs: &dyn FileSystemPort,
    root: &Path,
    plan: &ReadPlan,
    max_total_bytes: u64,
    progress: &(dyn Fn(Progress) + Send + Sync),
    opts: &CallOptions,
) -> Result<Read> {
    let mut out = Read::default();
    let mut tally = Tally::default();
    for w in &plan.wanted {
        opts.cancel.check()?;
        let mut path = root.to_path_buf();
        path.extend(w.path.split('/'));
        let stat = match fs.stat(&path, opts).await {
            Ok(Some(stat)) => stat,
            Ok(None) => continue,
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(_) => {
                tally.unreadable += 1;
                continue;
            }
        };
        if stat.kind != FileKind::File {
            continue;
        }
        if stat.size > w.max_bytes {
            tally.too_long += 1;
            continue;
        }
        if tally.over(stat.size, max_total_bytes) {
            continue;
        }
        let bytes = match fs.read_file(&path, opts).await {
            Ok(bytes) => bytes,
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(e) if e.code() == ErrorCode::NotFound => continue,
            Err(e) => {
                tracing::debug!(path = %w.path, code = %e.code(), "architecture: a file cannot be read");
                tally.unreadable += 1;
                continue;
            }
        };
        // The file may have grown since it was stat-ed.
        let bytes = bytes
            .get(..usize::try_from(w.max_bytes).unwrap_or(usize::MAX))
            .unwrap_or(&bytes);
        if tally.keep(w, bytes, &mut out.files) {
            report_reading(out.files.len(), progress);
        }
    }
    report_read(out.files.len(), progress);
    out.cuts = tally.cuts(max_total_bytes);
    Ok(out)
}

#[cfg(test)]
#[path = "walk_tests.rs"]
mod tests;
