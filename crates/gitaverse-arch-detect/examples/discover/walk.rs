//! The working-folder walk of the `discover` example (and of the test that discovers Gitaverse
//! itself): a breadth-first walk with `std::fs` that never enters a folder [`skip_dir`] names or
//! one holding a [`CACHE_TAG`] file, never follows or reads a symbolic link, and skips an entry
//! that disappears while it walks (other programs may be building in the tree). Then the files
//! [`plan`] chose are read within their byte limits, binary files skipped and `.env` files reduced
//! to names with [`env_names_only`] before anything else sees them.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "the example is the application layer: it walks and reads the folder"
)]

use std::collections::VecDeque;
use std::fs;
use std::io::Read as _;
use std::path::Path;
use std::sync::Arc;

use gitaverse_arch_detect::{Budget, CACHE_TAG, ReadPlan, env_names_only, plan, skip_dir};
use gitaverse_arch_model::{Cut, FileRole, SourceFile, TreeEntry};

/// The most directories the walk enters.
pub(crate) const MAX_DIRS: u64 = 20_000;

/// What a walk found.
#[derive(Debug, Default)]
pub(crate) struct Walked {
    /// Every file, repository-relative, sorted by path.
    pub(crate) tree: Vec<TreeEntry>,
    /// The walk's own cuts (directories and files listed).
    pub(crate) cuts: Vec<Cut>,
}

/// Lists the files below `root` (see the module documentation).
pub(crate) fn walk(root: &Path, budget: &Budget) -> Walked {
    let mut out = Walked::default();
    let mut queue: VecDeque<(std::path::PathBuf, String)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), String::new()));
    let (mut dirs, mut dirs_left, mut files_left) = (0_u64, 0_u64, 0_u64);
    while let Some((dir, rel)) = queue.pop_front() {
        if dirs >= MAX_DIRS {
            dirs_left += 1;
            continue;
        }
        dirs += 1;
        // A folder that disappeared, or that cannot be read, is skipped.
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<fs::DirEntry> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if kind.is_dir() {
                let full = entry.path();
                let tagged = fs::symlink_metadata(full.join(CACHE_TAG)).is_ok_and(|m| m.is_file());
                if !skip_dir(&name) && !tagged {
                    queue.push_back((full, path));
                }
            } else if kind.is_file() {
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if u64::try_from(out.tree.len()).unwrap_or(u64::MAX) >= budget.max_files_listed {
                    files_left += 1;
                    continue;
                }
                out.tree.push(TreeEntry {
                    path: Arc::from(path),
                    size: Some(meta.len()),
                });
            }
        }
    }
    out.tree.sort();
    if dirs_left > 0 {
        out.cuts.push(Cut {
            limit: Arc::from("directories"),
            detail: Arc::from(format!(
                "{MAX_DIRS} directories is the limit ({dirs_left} were left out)"
            )),
        });
    }
    if files_left > 0 {
        out.cuts.push(Cut {
            limit: Arc::from("files listed"),
            detail: Arc::from(format!(
                "{} files is the limit ({files_left} files were left out)",
                budget.max_files_listed
            )),
        });
    }
    out
}

/// Reads the files of `plan` below `root`: at most each file's `max_bytes`, never through a
/// symbolic link, binary and unreadable files skipped, env files reduced to names.
pub(crate) fn read(root: &Path, plan: &ReadPlan) -> Vec<SourceFile> {
    let mut out = Vec::new();
    for w in &plan.wanted {
        let full = root.join(w.path.as_ref());
        let Ok(meta) = fs::symlink_metadata(&full) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(file) = fs::File::open(&full) else {
            continue;
        };
        let mut bytes = Vec::new();
        if file.take(w.max_bytes).read_to_end(&mut bytes).is_err() {
            continue;
        }
        if bytes.iter().take(8000).any(|b| *b == 0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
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
    }
    out
}

/// Walks `root`, plans and reads: the tree, the files and every cut so far.
pub(crate) fn collect(root: &Path) -> (Vec<TreeEntry>, Vec<SourceFile>, Vec<Cut>) {
    let budget = Budget::default();
    let walked = walk(root, &budget);
    let planned = plan(&walked.tree, &budget);
    let files = read(root, &planned);
    let mut cuts = walked.cuts;
    cuts.extend(planned.cuts);
    (walked.tree, files, cuts)
}
