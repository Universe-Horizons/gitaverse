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
//!
//! The history of the drawings (the editor's History panel, the gallery's commit counts) comes
//! through [`ImaginationGit`], bound to one repository: [`BridgeImaginationGit`] answers it
//! through the [`GitBridge`](crate::GitBridge) (the core's file history, blobs and status), and
//! [`MemoryImaginationGit`] keeps a made-up history for the demo and the tests.
//! [`DrawingRenderer`] lets the diff pane show a `drawing.json` as pictures without depending on
//! the view crate that draws them.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_kernel::{BoxFuture, CallOptions};

use crate::bridge::{GitBridge, PathCommit};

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

// ------------------------------------------------------------------ history

/// Whether an Imagination tab's folder has a git history (Rust addition; read it with
/// [`AppState::imagination_git`](crate::AppState::imagination_git)).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ImaginationGitState {
    /// A repository (or the demo): the History panel and compare read its history through
    /// [`ImaginationGit`].
    Repository,
    /// A folder without git: drawings work and save as usual, but there is no history. The
    /// History panel shows [`NO_GIT_HISTORY`] with an "Initialize git…" button
    /// ([`AppStore::open_init`](crate::AppStore::open_init) with `folder`), and compare is
    /// hidden.
    NoGit {
        /// The folder (the Imagination tab's path).
        folder: String,
    },
}

impl ImaginationGitState {
    /// The folder has a git history.
    pub fn has_git(&self) -> bool {
        matches!(self, Self::Repository)
    }
}

/// The History panel's line in a folder without git.
pub const NO_GIT_HISTORY: &str = "Version history appears once this folder is a git repository.";

/// The most commits of one drawing's history that are listed.
pub const HISTORY_LIMIT: usize = 500;

/// The git history of one repository's drawings: Imagination's view of the repository's
/// commits. Paths are repository-relative with `/` (`.imagination/<drawing>/drawing.json`).
pub trait ImaginationGit: Send + Sync {
    /// The commits that changed `path`, newest first, following renames (at most
    /// [`HISTORY_LIMIT`]).
    ///
    /// # Errors
    ///
    /// When the history cannot be read (not a repository, git failed).
    fn history(&self, path: String) -> BoxFuture<'static, FsResult<Vec<PathCommit>>>;

    /// The bytes of `path` in commit `oid`; `None` when the file is not in that commit.
    ///
    /// # Errors
    ///
    /// When the commit cannot be read.
    fn read_at(&self, oid: String, path: String) -> BoxFuture<'static, FsResult<Option<Vec<u8>>>>;

    /// The paths under `prefix` with uncommitted changes (staged, unstaged or untracked).
    ///
    /// # Errors
    ///
    /// When the status cannot be read.
    fn uncommitted(&self, prefix: String) -> BoxFuture<'static, FsResult<Vec<String>>>;
}

/// The pictures of one page of a drawing in the diff pane: its label ("Page 2 · Cover",
/// empty for a one-page drawing) and its PNG before and after (`None` where the page, or the
/// file, does not exist on that side).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PagePicture {
    /// The page's label; empty when the drawing is one page.
    pub label: String,
    /// The older version's PNG.
    pub before: Option<Vec<u8>>,
    /// The newer version's PNG.
    pub after: Option<Vec<u8>>,
}

/// The pictures of the changed pages of two versions of a drawing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PagedPictures {
    /// At most a handful of changed pages, in the newer version's order.
    pub pages: Vec<PagePicture>,
    /// How many pages changed in all (may be more than `pages` holds).
    pub changed: usize,
}

/// Draws `drawing.json` bytes as a PNG thumbnail, `max_side` pixels on its long side at most;
/// `None` when the bytes are not a drawing this build reads. `gitaverse-ui-imagination`
/// implements it and `gitaverse-desktop` hands it to the diff pane.
pub trait DrawingRenderer: Send + Sync {
    /// The PNG thumbnail (of the first page).
    fn thumbnail_png(&self, drawing_json: &[u8], max_side: u32) -> Option<Vec<u8>>;

    /// The pictures of the changed pages of two versions (either may be missing). The default
    /// is one unlabelled pair of thumbnails.
    fn page_pictures(
        &self,
        before: Option<&[u8]>,
        after: Option<&[u8]>,
        max_side: u32,
    ) -> PagedPictures {
        PagedPictures {
            pages: vec![PagePicture {
                label: String::new(),
                before: before.and_then(|b| self.thumbnail_png(b, max_side)),
                after: after.and_then(|a| self.thumbnail_png(a, max_side)),
            }],
            changed: 1,
        }
    }
}

/// Whether a repository-relative path is a drawing's `drawing.json` under `.imagination/`.
pub fn is_drawing_file(path: &str) -> bool {
    path.starts_with(".imagination/") && path.ends_with("/drawing.json")
}

/// Whether a repository-relative path is an image the diff pane shows as a picture (a
/// drawing's `preview.png`, or any PNG).
pub fn is_png_file(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".png")
}

fn bridge_fs_error(e: &crate::bridge::BridgeError) -> FsError {
    let kind = if e.code == "NotFound" {
        FsErrorKind::NotFound
    } else {
        FsErrorKind::Other
    };
    FsError::new(kind, e.message.clone())
}

/// [`ImaginationGit`] through a [`GitBridge`], for the repository at `repo_path`.
#[derive(Clone)]
pub struct BridgeImaginationGit {
    bridge: Arc<dyn GitBridge>,
    repo_path: String,
}

impl fmt::Debug for BridgeImaginationGit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BridgeImaginationGit")
            .field("repo_path", &self.repo_path)
            .finish_non_exhaustive()
    }
}

impl BridgeImaginationGit {
    /// The history of the repository at `repo_path` through `bridge`.
    pub fn new(bridge: Arc<dyn GitBridge>, repo_path: impl Into<String>) -> Self {
        Self {
            bridge,
            repo_path: repo_path.into(),
        }
    }
}

impl ImaginationGit for BridgeImaginationGit {
    fn history(&self, path: String) -> BoxFuture<'static, FsResult<Vec<PathCommit>>> {
        let call = self.bridge.path_history(
            self.repo_path.clone(),
            path,
            HISTORY_LIMIT,
            CallOptions::default(),
        );
        Box::pin(async move { call.await.map_err(|e| bridge_fs_error(&e)) })
    }

    fn read_at(&self, oid: String, path: String) -> BoxFuture<'static, FsResult<Option<Vec<u8>>>> {
        let call = self
            .bridge
            .read_at(self.repo_path.clone(), oid, path, CallOptions::default());
        Box::pin(async move { call.await.map_err(|e| bridge_fs_error(&e)) })
    }

    fn uncommitted(&self, prefix: String) -> BoxFuture<'static, FsResult<Vec<String>>> {
        let call =
            self.bridge
                .uncommitted_paths(self.repo_path.clone(), prefix, CallOptions::default());
        Box::pin(async move { call.await.map_err(|e| bridge_fs_error(&e)) })
    }
}

/// One commit of a [`MemoryImaginationGit`].
#[derive(Debug, Clone)]
struct MemoryCommit {
    commit: PathCommit,
    /// Every file of the commit's tree.
    tree: BTreeMap<String, Arc<[u8]>>,
    /// The files it renamed: `(from, to)`.
    renames: Vec<(String, String)>,
}

#[derive(Debug, Default)]
struct MemoryHistory {
    /// Oldest first.
    commits: Vec<MemoryCommit>,
    uncommitted: Vec<String>,
}

/// [`ImaginationGit`] in memory: a linear history built with [`MemoryImaginationGit::commit`],
/// for the demo repository's sketchbook and the tests. Clones share the history.
#[derive(Debug, Clone, Default)]
pub struct MemoryImaginationGit {
    inner: Arc<Mutex<MemoryHistory>>,
}

impl MemoryImaginationGit {
    /// An empty history.
    pub fn new() -> Self {
        Self::default()
    }

    fn inner(&self) -> MutexGuard<'_, MemoryHistory> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records a commit on top of the history: `changes` sets (or, with `None`, deletes)
    /// files, and `renames` moves files (`(from, to)`) before the changes apply. Returns the
    /// commit's id (`m1`, `m2`, ...).
    pub fn commit(
        &self,
        summary: &str,
        author: &str,
        time_ms: i64,
        renames: &[(&str, &str)],
        changes: &[(&str, Option<&[u8]>)],
    ) -> String {
        let mut h = self.inner();
        let mut tree = h.commits.last().map(|c| c.tree.clone()).unwrap_or_default();
        for (from, to) in renames {
            if let Some(bytes) = tree.remove(*from) {
                tree.insert((*to).to_owned(), bytes);
            }
        }
        for (path, bytes) in changes {
            match bytes {
                Some(b) => tree.insert((*path).to_owned(), Arc::from(*b)),
                None => tree.remove(*path),
            };
        }
        let oid = format!("m{}", h.commits.len() + 1);
        h.commits.push(MemoryCommit {
            commit: PathCommit {
                oid: oid.clone(),
                summary: summary.to_owned(),
                author: author.to_owned(),
                time_ms,
                path: String::new(),
            },
            tree,
            renames: renames
                .iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect(),
        });
        oid
    }

    /// Sets the paths [`ImaginationGit::uncommitted`] reports.
    pub fn set_uncommitted(&self, paths: &[&str]) {
        self.inner().uncommitted = paths.iter().map(|p| (*p).to_owned()).collect();
    }
}

impl ImaginationGit for MemoryImaginationGit {
    fn history(&self, path: String) -> BoxFuture<'static, FsResult<Vec<PathCommit>>> {
        let h = self.inner();
        let mut out = Vec::new();
        let mut path = path;
        let empty = BTreeMap::new();
        for (i, c) in h.commits.iter().enumerate().rev() {
            let parent = i.checked_sub(1).map_or(&empty, |p| &h.commits[p].tree);
            let renamed_from = c
                .renames
                .iter()
                .find(|(_, to)| *to == path)
                .map(|(from, _)| from.clone());
            let before = renamed_from.as_ref().unwrap_or(&path);
            if c.tree.get(&path) != parent.get(before) || renamed_from.is_some() {
                out.push(PathCommit {
                    path: path.clone(),
                    ..c.commit.clone()
                });
            }
            if let Some(from) = renamed_from {
                path = from;
            }
            if out.len() >= HISTORY_LIMIT {
                break;
            }
        }
        ready(Ok(out))
    }

    fn read_at(&self, oid: String, path: String) -> BoxFuture<'static, FsResult<Option<Vec<u8>>>> {
        let h = self.inner();
        let result = match h.commits.iter().find(|c| c.commit.oid == oid) {
            Some(c) => Ok(c.tree.get(&path).map(|b| b.to_vec())),
            None => Err(FsError::new(
                FsErrorKind::NotFound,
                format!("Unknown commit {oid}"),
            )),
        };
        ready(result)
    }

    fn uncommitted(&self, prefix: String) -> BoxFuture<'static, FsResult<Vec<String>>> {
        let h = self.inner();
        ready(Ok(h
            .uncommitted
            .iter()
            .filter(|p| p.starts_with(&prefix))
            .cloned()
            .collect()))
    }
}

/// Imagination's settings that follow the user (the pen pressure curve, the navigation puck,
/// the brush presets), kept as one JSON object in the app settings (`ui.imagination`). The
/// view crate owns the object's shape; this contract only loads and saves its text.
pub trait ImaginationPrefs: Send + Sync {
    /// The saved settings as JSON text, `None` when none were saved (or they cannot be read).
    fn load(&self) -> BoxFuture<'static, Option<String>>;

    /// Saves the settings (JSON text of an object).
    ///
    /// # Errors
    ///
    /// The message for the user when they cannot be saved.
    fn save(&self, json: String) -> BoxFuture<'static, Result<(), String>>;
}

/// [`ImaginationPrefs`] in memory (the tests, and windows without a core). Clones share the
/// value.
#[derive(Debug, Clone, Default)]
pub struct MemoryImaginationPrefs {
    value: Arc<Mutex<Option<String>>>,
    saves: Arc<Mutex<usize>>,
}

impl MemoryImaginationPrefs {
    /// No saved settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// The saved JSON text (for tests).
    pub fn value(&self) -> Option<String> {
        self.value
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// How many times the settings were saved (for tests).
    pub fn saves(&self) -> usize {
        *self.saves.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ImaginationPrefs for MemoryImaginationPrefs {
    fn load(&self) -> BoxFuture<'static, Option<String>> {
        Box::pin(std::future::ready(self.value()))
    }

    fn save(&self, json: String) -> BoxFuture<'static, Result<(), String>> {
        *self.value.lock().unwrap_or_else(PoisonError::into_inner) = Some(json);
        *self.saves.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Box::pin(std::future::ready(Ok(())))
    }
}

/// [`ImaginationPrefs`] through the [`GitBridge`]: the core's settings (`ui.imagination`).
pub struct BridgeImaginationPrefs {
    bridge: Arc<dyn GitBridge>,
}

impl fmt::Debug for BridgeImaginationPrefs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BridgeImaginationPrefs")
            .finish_non_exhaustive()
    }
}

impl BridgeImaginationPrefs {
    /// The settings through `bridge`.
    pub fn new(bridge: Arc<dyn GitBridge>) -> Self {
        Self { bridge }
    }
}

impl ImaginationPrefs for BridgeImaginationPrefs {
    fn load(&self) -> BoxFuture<'static, Option<String>> {
        let call = self.bridge.imagination_settings(CallOptions::default());
        Box::pin(async move { call.await.ok().flatten() })
    }

    fn save(&self, json: String) -> BoxFuture<'static, Result<(), String>> {
        let call = self
            .bridge
            .set_imagination_settings(json, CallOptions::default());
        Box::pin(async move { call.await.map_err(|e| e.message) })
    }
}

#[cfg(test)]
mod tests;
