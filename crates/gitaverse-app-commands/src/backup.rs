//! `UndoBackupStrategy`: stores the dirty worktree files a command is about to discard as a
//! backup commit (Strategy; architecture.md §13; port of `commands/backup.ts`).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use gitaverse_domain::{
    Oid, RepoPath, RepoRelativePath, StatusCode, StatusEntry, TreeEntry, TreeEntryType,
    UntrackedMode,
};
use gitaverse_kernel::{ErrorCode, Result};
use gitaverse_ports::{FileKind, FileSystemPort, Pathspec, StatusOptions};
use serde::Serialize;

use crate::handler::CommandContext;
use crate::internal::support::{aborted, command_error};

/// Options of [`UndoBackupStrategy::capture`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupOptions {
    /// Also back up ignored files (when the command removes ignored files, e.g. `clean -x`).
    pub include_ignored: bool,
    /// Size cap: above it no backup is taken (and the snapshot carries a warning).
    pub max_bytes: u64,
}

/// Outcome of [`UndoBackupStrategy::capture_detailed`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BackupOutcome {
    /// Nothing under the paths is dirty.
    Clean,
    /// Over the cap; `bytes` is what the walk had summed when it stopped (above `max_bytes`),
    /// not the full size.
    TooLarge {
        /// Bytes summed so far.
        bytes: u64,
        /// The cap.
        max_bytes: u64,
    },
    /// The backup commit.
    Captured {
        /// The commit (no ref points at it; the snapshot commit lists it as a parent).
        commit: Oid,
        /// Repository-relative paths in the backup, sorted.
        paths: Vec<String>,
        /// Their total size.
        bytes: u64,
        /// Dirty paths that could not be read (lossy names, vanished files).
        skipped: Vec<String>,
    },
}

struct SizedFile {
    path: RepoRelativePath,
    mode: u32,
}

/// Running total of the sizes found; the walk stops once it passes `max`.
struct SizeBudget {
    bytes: u64,
    max: u64,
}

impl SizeBudget {
    fn exceeded(&self) -> bool {
        self.bytes > self.max
    }
}

struct FileBlob {
    path: String,
    oid: Oid,
    mode: &'static str,
}

#[derive(Default)]
struct DirNode {
    files: BTreeMap<String, FileBlob>,
    dirs: BTreeMap<String, DirNode>,
}

/// True when the worktree file exists and differs from HEAD (staged, unstaged or untracked).
fn is_dirty_file(e: &StatusEntry) -> bool {
    if e.worktree == StatusCode::Deleted
        || (e.index == StatusCode::Deleted && e.worktree == StatusCode::Unmodified)
    {
        return false;
    }
    if e.modes.worktree == "160000" || e.modes.index == "160000" {
        return false;
    }
    e.index != StatusCode::Unmodified || e.worktree != StatusCode::Unmodified
}

fn native(root: &RepoPath, rel: &RepoRelativePath) -> std::path::PathBuf {
    Path::new(root.join(rel).as_str()).to_path_buf()
}

/// Captures dirty files under the given paths into a commit (no ref points at it; the snapshot
/// commit lists it as a parent, which keeps it reachable through `gc`).
///
/// Deviation from the plan's "temporary index + `add -A`": `WorkingTreePort::stage` cannot
/// target another index file, so the files are read through `FileSystemPort`, stored with
/// `hash-object -w` and assembled with `mktree` + `commit-tree`. The result is the same commit a
/// temporary index would give for these paths, with two limitations: symbolic links are stored
/// as the content they point to, and only the executable bit of the mode is kept.
pub struct UndoBackupStrategy {
    fs: Arc<dyn FileSystemPort>,
}

impl std::fmt::Debug for UndoBackupStrategy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UndoBackupStrategy").finish_non_exhaustive()
    }
}

impl UndoBackupStrategy {
    /// A strategy reading worktree files through `fs`.
    pub fn new(fs: Arc<dyn FileSystemPort>) -> Self {
        Self { fs }
    }

    /// The backup commit, or `None` when nothing under `paths` is dirty or the dirty files
    /// exceed `opts.max_bytes`.
    ///
    /// # Errors
    ///
    /// The status, file system or object ports' errors, `Cancelled` on cancellation.
    pub async fn capture(
        &self,
        ctx: &CommandContext,
        paths: &[Pathspec],
        opts: &BackupOptions,
    ) -> Result<Option<Oid>> {
        Ok(match self.capture_detailed(ctx, paths, opts).await? {
            BackupOutcome::Captured { commit, .. } => Some(commit),
            _ => None,
        })
    }

    /// Like [`capture`](Self::capture), reporting why no backup was taken and what was
    /// captured.
    ///
    /// # Errors
    ///
    /// As [`capture`](Self::capture).
    pub async fn capture_detailed(
        &self,
        ctx: &CommandContext,
        paths: &[Pathspec],
        opts: &BackupOptions,
    ) -> Result<BackupOutcome> {
        let repo = ctx.info();
        let Some(root) = repo.worktree.clone() else {
            return Ok(BackupOutcome::Clean);
        };
        if paths.is_empty() {
            return Ok(BackupOutcome::Clean);
        }
        let o = ctx.call_options();
        let status = ctx
            .engine
            .status
            .status(
                repo,
                &StatusOptions {
                    untracked: UntrackedMode::All,
                    ignored: opts.include_ignored,
                    paths: paths.to_vec(),
                },
                &o,
            )
            .await?;
        let dirty: Vec<&StatusEntry> = status
            .entries
            .iter()
            .filter(|e| {
                is_dirty_file(e) && (opts.include_ignored || e.worktree != StatusCode::Ignored)
            })
            .collect();
        if dirty.is_empty() {
            return Ok(BackupOutcome::Clean);
        }

        let mut skipped: Vec<String> = Vec::new();
        let mut sized: Vec<SizedFile> = Vec::new();
        let mut budget = SizeBudget {
            bytes: 0,
            max: opts.max_bytes,
        };
        for entry in dirty {
            if ctx.cancel.is_cancelled() {
                return aborted(&ctx.cancel);
            }
            if entry.path_lossy {
                skipped.push(entry.path.as_str().to_owned());
                continue;
            }
            self.collect_files(
                ctx,
                &root,
                entry.path.clone(),
                &mut sized,
                &mut skipped,
                &mut budget,
            )
            .await?;
            // Over the cap: stop walking (an ignored `node_modules` can hold a million files).
            if budget.exceeded() {
                return Ok(BackupOutcome::TooLarge {
                    bytes: budget.bytes,
                    max_bytes: opts.max_bytes,
                });
            }
        }
        let bytes = budget.bytes;
        if sized.is_empty() {
            return Ok(BackupOutcome::Clean);
        }

        let mut tree = DirNode::default();
        for file in sized {
            if ctx.cancel.is_cancelled() {
                return aborted(&ctx.cancel);
            }
            let data = match self.fs.read_file(&native(&root, &file.path), &o).await {
                Ok(data) => data,
                // A file removed between status and read is simply not dirty any more.
                Err(e) if e.code() == ErrorCode::NotFound => {
                    skipped.push(file.path.as_str().to_owned());
                    continue;
                }
                Err(e) => return Err(e),
            };
            let oid = ctx.engine.ref_update.hash_object(repo, &data, &o).await?;
            insert(
                &mut tree,
                FileBlob {
                    path: file.path.as_str().to_owned(),
                    oid,
                    mode: if file.mode & 0o111 != 0 {
                        "100755"
                    } else {
                        "100644"
                    },
                },
            );
        }
        let top = write_tree(ctx, &tree).await?;
        let commit = ctx
            .engine
            .ref_update
            .commit_tree(repo, &top, &[], "gitaverse undo backup\n", &o)
            .await?;
        let mut captured = Vec::new();
        collect(&tree, &mut captured);
        captured.sort();
        Ok(BackupOutcome::Captured {
            commit,
            paths: captured,
            bytes,
            skipped,
        })
    }

    /// Adds the file at `path`, or every file below it when status reported a directory (an
    /// untracked or ignored directory as a whole), until `budget` is exceeded. Nested
    /// repositories (`.git`) and symbolic links inside directories are skipped.
    fn collect_files<'a>(
        &'a self,
        ctx: &'a CommandContext,
        root: &'a RepoPath,
        path: RepoRelativePath,
        out: &'a mut Vec<SizedFile>,
        skipped: &'a mut Vec<String>,
        budget: &'a mut SizeBudget,
    ) -> gitaverse_kernel::BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let o = ctx.call_options();
            let abs = native(root, &path);
            let st = self.fs.stat(&abs, &o).await?;
            match st.map(|s| (s.kind, s.size, s.mode)) {
                Some((FileKind::File, size, mode)) => {
                    out.push(SizedFile { path, mode });
                    budget.bytes = budget.bytes.saturating_add(size);
                    return Ok(());
                }
                Some((FileKind::Directory, _, _)) => {}
                _ => {
                    skipped.push(path.as_str().to_owned());
                    return Ok(());
                }
            }
            let mut entries = self.fs.read_dir(&abs, &o).await?;
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            for e in entries {
                if ctx.cancel.is_cancelled() {
                    return aborted(&ctx.cancel);
                }
                if budget.exceeded() {
                    return Ok(());
                }
                if e.name == ".git" || e.kind == FileKind::Symlink {
                    continue;
                }
                let child = e
                    .name
                    .to_str()
                    .and_then(|n| RepoRelativePath::parse(&format!("{path}/{n}")).ok());
                match child {
                    Some(child) => {
                        self.collect_files(ctx, root, child, out, skipped, budget)
                            .await?;
                    }
                    None => skipped.push(format!("{path}/{}", e.name.to_string_lossy())),
                }
            }
            Ok(())
        })
    }
}

fn component(name: &str) -> Result<RepoRelativePath> {
    match RepoRelativePath::parse(name) {
        Ok(p) if !p.as_str().contains('/') => Ok(p),
        _ => Err(command_error(
            ErrorCode::InvalidArgument,
            "commands.backup.badName",
            "A path component cannot be backed up.",
        )
        .with_detail("name", name)),
    }
}

fn write_tree<'a>(
    ctx: &'a CommandContext,
    node: &'a DirNode,
) -> gitaverse_kernel::BoxFuture<'a, Result<Oid>> {
    Box::pin(async move {
        let mut entries = Vec::new();
        for (name, dir) in &node.dirs {
            let sub = write_tree(ctx, dir).await?;
            entries.push(TreeEntry {
                path: component(name)?,
                mode: "040000".to_owned(),
                entry_type: TreeEntryType::Tree,
                oid: sub,
                size: None,
            });
        }
        for (name, file) in &node.files {
            entries.push(TreeEntry {
                path: component(name)?,
                mode: file.mode.to_owned(),
                entry_type: TreeEntryType::Blob,
                oid: file.oid.clone(),
                size: None,
            });
        }
        ctx.engine
            .ref_update
            .mktree(ctx.info(), &entries, &ctx.call_options())
            .await
    })
}

fn insert(root: &mut DirNode, blob: FileBlob) {
    let mut parts: Vec<String> = blob.path.split('/').map(str::to_owned).collect();
    let last = parts.pop().unwrap_or_default();
    let mut node = root;
    for part in parts {
        node = node.dirs.entry(part).or_default();
    }
    node.files.insert(last, blob);
}

fn collect(node: &DirNode, out: &mut Vec<String>) {
    for f in node.files.values() {
        out.push(f.path.clone());
    }
    for d in node.dirs.values() {
        collect(d, out);
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_domain::StatusModes;

    use super::*;

    fn status(x: StatusCode, y: StatusCode, mode: &str) -> StatusEntry {
        StatusEntry {
            path: RepoRelativePath::parse("f").unwrap_or_else(|_| unreachable!()),
            orig_path: None,
            index: x,
            worktree: y,
            submodule: None,
            modes: StatusModes {
                head: "100644".to_owned(),
                index: mode.to_owned(),
                worktree: mode.to_owned(),
            },
            conflict: None,
            path_lossy: false,
        }
    }

    #[test]
    fn a_file_is_dirty_when_it_exists_and_differs_from_head() {
        use StatusCode::{Added, Deleted, Modified, Unmodified, Untracked};
        let file = |x, y| is_dirty_file(&status(x, y, "100644"));
        // Present and changed on either side.
        assert!(file(Modified, Unmodified));
        assert!(file(Unmodified, Modified));
        assert!(file(Added, Modified));
        assert!(file(Untracked, Untracked));
        // Deleted from the worktree, or staged as deleted and absent: nothing to read.
        assert!(!file(Unmodified, Deleted));
        assert!(!file(Modified, Deleted));
        assert!(!file(Deleted, Unmodified));
        assert!(!file(Unmodified, Unmodified));
        // Submodules (gitlinks) on either side are never backed up.
        let mut sub = status(Modified, Modified, "100644");
        sub.modes.index = "160000".to_owned();
        assert!(!is_dirty_file(&sub));
        sub.modes.index = "100644".to_owned();
        sub.modes.worktree = "160000".to_owned();
        assert!(!is_dirty_file(&sub));
    }

    #[test]
    fn a_tree_component_is_one_path_segment() {
        assert_eq!(
            component("a.txt").map(|p| p.as_str().to_owned()).ok(),
            Some("a.txt".to_owned())
        );
        let err = component("a/b").err().map(|e| e.code());
        assert_eq!(err, Some(ErrorCode::InvalidArgument));
        assert!(component("..").is_err());
    }
}
