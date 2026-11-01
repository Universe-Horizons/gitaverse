//! Imagination's file access (Rust addition): the contract the sketchbook reads and writes a
//! repository's `.imagination/` folder through, and an in-memory implementation.
//!
//! Like [`GitBridge`](crate::GitBridge), the contract lives in the view model so that the view
//! crate (`gitaverse-ui-imagination`) depends on nothing below the UI layer: `gitaverse-ui-repo`
//! implements it over `gitaverse_ports::FileSystemPort` (the OS adapter of
//! `gitaverse-adapter-os`), and `gitaverse-desktop` injects that implementation into each
//! Imagination tab. [`MemoryImaginationFs`] keeps the files in memory: the demo repository's
//! sketchbook (nothing is written to disk) and the view tests.
//!
//! Every method returns a `'static` future, so the view can run it on GPUI's executors.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_kernel::BoxFuture;

/// Why a file operation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FsErrorKind {
    /// The path (or the parent directory of a write) does not exist.
    NotFound,
    /// Any other failure (permissions, a busy file, a full disk).
    Other,
}

/// A failed file operation: its kind and a message for the user (already rendered).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FsError {
    /// The kind of failure.
    pub kind: FsErrorKind,
    /// What went wrong, for the user.
    pub message: String,
}

impl FsError {
    /// A failure of `kind` with `message`.
    pub fn new(kind: FsErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// `path` does not exist.
    pub fn not_found(path: &Path) -> Self {
        Self::new(
            FsErrorKind::NotFound,
            format!("Path not found: {}", path.display()),
        )
    }
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FsError {}

/// The result of a file operation.
pub type FsResult<T> = Result<T, FsError>;

/// The file operations Imagination needs. Paths are absolute native paths under a
/// repository's `.imagination/` folder.
pub trait ImaginationFs: Send + Sync {
    /// The bytes of a file.
    ///
    /// # Errors
    ///
    /// [`FsErrorKind::NotFound`] when the file does not exist.
    fn read(&self, path: PathBuf) -> BoxFuture<'static, FsResult<Vec<u8>>>;

    /// Writes through a hidden temporary sibling and a rename, so readers see the old or the
    /// new bytes, never a partial file. The parent directory must exist.
    ///
    /// # Errors
    ///
    /// [`FsErrorKind::NotFound`] when the parent directory does not exist.
    fn write_atomic(&self, path: PathBuf, bytes: Vec<u8>) -> BoxFuture<'static, FsResult<()>>;

    /// The names of the sub-directories of `path`, in no particular order (empty when `path`
    /// does not exist).
    ///
    /// # Errors
    ///
    /// When the directory cannot be listed.
    fn list_dirs(&self, path: PathBuf) -> BoxFuture<'static, FsResult<Vec<String>>>;

    /// Whether a file or directory exists at `path` (every failure reads as `false`).
    fn exists(&self, path: PathBuf) -> BoxFuture<'static, bool>;

    /// Creates `path` and its missing parents; succeeds when it already exists.
    ///
    /// # Errors
    ///
    /// When a directory cannot be created.
    fn create_dir_all(&self, path: PathBuf) -> BoxFuture<'static, FsResult<()>>;

    /// Renames a file or directory.
    ///
    /// # Errors
    ///
    /// [`FsErrorKind::NotFound`] when `from` does not exist.
    fn rename(&self, from: PathBuf, to: PathBuf) -> BoxFuture<'static, FsResult<()>>;

    /// Removes a directory and everything in it; succeeds when it is already gone.
    ///
    /// # Errors
    ///
    /// When something cannot be removed.
    fn remove_dir_all(&self, path: PathBuf) -> BoxFuture<'static, FsResult<()>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Dir,
    File(Arc<[u8]>),
}

/// [`ImaginationFs`] in memory: a map from path to directory or file. Every future is ready
/// when it is returned. Clones share the same files.
#[derive(Debug, Clone, Default)]
pub struct MemoryImaginationFs {
    nodes: Arc<Mutex<BTreeMap<PathBuf, Node>>>,
}

impl MemoryImaginationFs {
    /// An empty file system.
    pub fn new() -> Self {
        Self::default()
    }

    fn nodes(&self) -> MutexGuard<'_, BTreeMap<PathBuf, Node>> {
        self.nodes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The bytes of a file, `None` when there is no file at `path` (for tests).
    pub fn file(&self, path: &Path) -> Option<Vec<u8>> {
        match self.nodes().get(path) {
            Some(Node::File(bytes)) => Some(bytes.to_vec()),
            _ => None,
        }
    }

    /// Whether a directory exists at `path` (for tests).
    pub fn is_dir(&self, path: &Path) -> bool {
        self.nodes().get(path) == Some(&Node::Dir)
    }

    /// Every file path, sorted (for tests).
    pub fn files(&self) -> Vec<PathBuf> {
        self.nodes()
            .iter()
            .filter(|(_, n)| matches!(n, Node::File(_)))
            .map(|(p, _)| p.clone())
            .collect()
    }

    /// Writes `bytes` at `path`, creating the parent directories (for tests that prepare a
    /// folder).
    pub fn put(&self, path: &Path, bytes: &[u8]) {
        let mut nodes = self.nodes();
        for dir in path.ancestors().skip(1) {
            if dir.as_os_str().is_empty() {
                break;
            }
            nodes.insert(dir.to_path_buf(), Node::Dir);
        }
        nodes.insert(path.to_path_buf(), Node::File(Arc::from(bytes)));
    }

    /// The bytes all files hold together (paths not counted).
    pub fn size_bytes(&self) -> usize {
        self.nodes()
            .values()
            .map(|n| match n {
                Node::Dir => 0,
                Node::File(bytes) => bytes.len(),
            })
            .sum()
    }

    fn create_dirs(nodes: &mut BTreeMap<PathBuf, Node>, path: &Path) -> FsResult<()> {
        let mut missing = Vec::new();
        for dir in path.ancestors() {
            if dir.as_os_str().is_empty() {
                break;
            }
            match nodes.get(dir) {
                Some(Node::Dir) => break,
                Some(Node::File(_)) => {
                    return Err(FsError::new(
                        FsErrorKind::Other,
                        format!("Not a directory: {}", dir.display()),
                    ));
                }
                None => missing.push(dir.to_path_buf()),
            }
        }
        for dir in missing {
            nodes.insert(dir, Node::Dir);
        }
        Ok(())
    }

    /// The paths at or below `path`.
    fn subtree(nodes: &BTreeMap<PathBuf, Node>, path: &Path) -> Vec<PathBuf> {
        nodes
            .range(path.to_path_buf()..)
            .take_while(|(p, _)| p.starts_with(path))
            .map(|(p, _)| p.clone())
            .collect()
    }
}

fn ready<T: Send + 'static>(value: T) -> BoxFuture<'static, T> {
    Box::pin(std::future::ready(value))
}

impl ImaginationFs for MemoryImaginationFs {
    fn read(&self, path: PathBuf) -> BoxFuture<'static, FsResult<Vec<u8>>> {
        ready(self.file(&path).ok_or_else(|| FsError::not_found(&path)))
    }

    fn write_atomic(&self, path: PathBuf, bytes: Vec<u8>) -> BoxFuture<'static, FsResult<()>> {
        let mut nodes = self.nodes();
        let parent_ok = path
            .parent()
            .is_none_or(|p| p.as_os_str().is_empty() || nodes.get(p) == Some(&Node::Dir));
        let result = if !parent_ok {
            Err(FsError::not_found(path.parent().unwrap_or(&path)))
        } else if nodes.get(&path) == Some(&Node::Dir) {
            Err(FsError::new(
                FsErrorKind::Other,
                format!("Is a directory: {}", path.display()),
            ))
        } else {
            nodes.insert(path, Node::File(Arc::from(bytes)));
            Ok(())
        };
        ready(result)
    }

    fn list_dirs(&self, path: PathBuf) -> BoxFuture<'static, FsResult<Vec<String>>> {
        let nodes = self.nodes();
        let names = Self::subtree(&nodes, &path)
            .into_iter()
            .filter(|p| p.parent() == Some(path.as_path()) && nodes.get(p) == Some(&Node::Dir))
            .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_owned))
            .collect();
        ready(Ok(names))
    }

    fn exists(&self, path: PathBuf) -> BoxFuture<'static, bool> {
        ready(self.nodes().contains_key(&path))
    }

    fn create_dir_all(&self, path: PathBuf) -> BoxFuture<'static, FsResult<()>> {
        ready(Self::create_dirs(&mut self.nodes(), &path))
    }

    fn rename(&self, from: PathBuf, to: PathBuf) -> BoxFuture<'static, FsResult<()>> {
        let mut nodes = self.nodes();
        if !nodes.contains_key(&from) {
            return ready(Err(FsError::not_found(&from)));
        }
        if from == to {
            return ready(Ok(()));
        }
        if to.starts_with(&from) {
            return ready(Err(FsError::new(
                FsErrorKind::Other,
                format!("Cannot move {} into itself", from.display()),
            )));
        }
        if nodes.contains_key(&to) {
            return ready(Err(FsError::new(
                FsErrorKind::Other,
                format!("Already exists: {}", to.display()),
            )));
        }
        let parent_ok = to
            .parent()
            .is_none_or(|p| p.as_os_str().is_empty() || nodes.get(p) == Some(&Node::Dir));
        if !parent_ok {
            return ready(Err(FsError::not_found(to.parent().unwrap_or(&to))));
        }
        for old in Self::subtree(&nodes, &from) {
            if let Some(node) = nodes.remove(&old) {
                let rest = old.strip_prefix(&from).unwrap_or(Path::new(""));
                let new = if rest.as_os_str().is_empty() {
                    to.clone()
                } else {
                    to.join(rest)
                };
                nodes.insert(new, node);
            }
        }
        ready(Ok(()))
    }

    fn remove_dir_all(&self, path: PathBuf) -> BoxFuture<'static, FsResult<()>> {
        let mut nodes = self.nodes();
        for p in Self::subtree(&nodes, &path) {
            nodes.remove(&p);
        }
        ready(Ok(()))
    }
}

#[cfg(test)]
mod tests;
