//! In-memory [`FileSystemPort`] with injectable failures (port of
//! `fs/in-memory-file-system.ts`).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result, TimerSource};
use gitaverse_ports::{DirEntry, FileKind, FileStat, FileSystemPort, RemoveOptions};

use crate::fault::ErrorLike;
use crate::internal::lock;

/// The methods of [`FileSystemPort`]; [`InMemoryFileSystem::fail_next`] targets one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileSystemOp {
    /// `read_file`.
    ReadFile,
    /// `read_text`.
    ReadText,
    /// `write_file_atomic`.
    WriteFileAtomic,
    /// `stat`.
    Stat,
    /// `read_dir`.
    ReadDir,
    /// `mkdirp`.
    Mkdirp,
    /// `remove`.
    Remove,
    /// `realpath`.
    Realpath,
    /// `rename`.
    Rename,
    /// `exists`.
    Exists,
}

impl FileSystemOp {
    /// The TypeScript method name (`readFile`, ...).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadFile => "readFile",
            Self::ReadText => "readText",
            Self::WriteFileAtomic => "writeFileAtomic",
            Self::Stat => "stat",
            Self::ReadDir => "readDir",
            Self::Mkdirp => "mkdirp",
            Self::Remove => "remove",
            Self::Realpath => "realpath",
            Self::Rename => "rename",
            Self::Exists => "exists",
        }
    }
}

/// Options of [`InMemoryFileSystem::with_options`].
#[derive(Clone, Default)]
pub struct InMemoryFileSystemOptions {
    /// Windows semantics: `\` and `/` both separate, absolute paths start with a drive (`C:\`)
    /// or a UNC share (`\\server\share`), names compare case-insensitively.
    pub windows: bool,
    /// Stamps `mtime_ms` (its `now()` in milliseconds); a counter starting at 0 when absent.
    pub clock: Option<Arc<dyn TimerSource>>,
}

/// One entry of [`InMemoryFileSystem::list`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsListEntry {
    /// Native path.
    pub path: String,
    /// Kind of the entry itself (links are not followed).
    pub kind: FileKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Location {
    /// `""` on POSIX, `C:` or `//server/share` on Windows.
    root: String,
    segs: Vec<String>,
}

impl Location {
    fn parent(&self) -> Self {
        let mut segs = self.segs.clone();
        segs.pop();
        Self {
            root: self.root.clone(),
            segs,
        }
    }

    fn prefix(&self, n: usize) -> Self {
        Self {
            root: self.root.clone(),
            segs: self.segs[..n].to_vec(),
        }
    }
}

#[derive(Debug, Clone)]
enum Content {
    File { data: Vec<u8>, mode: u32 },
    Directory,
    Symlink { target: String },
}

impl Content {
    fn kind(&self) -> FileKind {
        match self {
            Self::File { .. } => FileKind::File,
            Self::Directory => FileKind::Directory,
            Self::Symlink { .. } => FileKind::Symlink,
        }
    }
}

#[derive(Debug, Clone)]
struct Entry {
    loc: Location,
    content: Content,
    mtime_ms: i64,
}

struct Resolved {
    loc: Location,
    key: String,
    /// `None` when the final component does not exist.
    entry: Option<Entry>,
}

const MAX_LINK_DEPTH: usize = 40;

#[derive(Default)]
struct FsState {
    entries: BTreeMap<String, Entry>,
    tick: i64,
    writes: Vec<String>,
    failures: HashMap<FileSystemOp, VecDeque<AppError>>,
}

/// A file system held in a map.
///
/// Paths must be absolute (`/a/b`; `C:\a` or `\\srv\share\a` with `windows`) and are
/// normalised (`.`/`..` resolved, duplicate separators removed). Roots always exist. Symbolic
/// links are followed by `read_file`, `read_text`, `stat`, `realpath`, `exists`,
/// `write_file_atomic` and in intermediate path components; `remove` and `rename` act on the
/// link.
///
/// `write_file_atomic` is all-or-nothing: on any failure (missing parent, target is a
/// directory, an injected failure) the previous content is untouched and no temporary file
/// remains. Every operation returns `Cancelled` for a cancelled token and the error queued by
/// [`fail_next`](Self::fail_next). Paths are read with `to_string_lossy`.
pub struct InMemoryFileSystem {
    windows: bool,
    clock: Option<Arc<dyn TimerSource>>,
    state: Mutex<FsState>,
}

impl Default for InMemoryFileSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for InMemoryFileSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InMemoryFileSystem")
            .field("windows", &self.windows)
            .field("entries", &lock(&self.state).entries.len())
            .finish_non_exhaustive()
    }
}

fn not_found(path: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new("testing.fs.notFound", "No such file or directory."),
    )
    .with_path(path)
}

fn io(path: &str, os_code: &'static str, fallback: &'static str) -> AppError {
    let key = match os_code {
        "EISDIR" => "testing.fs.eisdir",
        "ENOTDIR" => "testing.fs.enotdir",
        "EEXIST" => "testing.fs.eexist",
        "EPERM" => "testing.fs.eperm",
        "ENOTEMPTY" => "testing.fs.enotempty",
        "EINVAL" => "testing.fs.einval",
        _ => "testing.fs.eloop",
    };
    AppError::new(ErrorCode::Io, Message::new(key, fallback))
        .with_path(path)
        .with_detail("osCode", os_code)
}

fn invalid_path(path: &str) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new("testing.fs.notAbsolute", "Paths must be absolute."),
    )
    .with_path(path)
}

fn ready<'a, T: Send + 'a>(value: T) -> BoxFuture<'a, T> {
    Box::pin(std::future::ready(value))
}

impl InMemoryFileSystem {
    /// An empty POSIX file system whose `mtime_ms` is a counter.
    pub fn new() -> Self {
        Self::with_options(InMemoryFileSystemOptions::default())
    }

    /// An empty file system with `options`.
    pub fn with_options(options: InMemoryFileSystemOptions) -> Self {
        Self {
            windows: options.windows,
            clock: options.clock,
            state: Mutex::default(),
        }
    }

    /// An empty file system with Windows semantics.
    pub fn windows() -> Self {
        Self::with_options(InMemoryFileSystemOptions {
            windows: true,
            clock: None,
        })
    }

    /// Native paths written by `write_file_atomic`, in order; seeding is not recorded.
    pub fn writes(&self) -> Vec<String> {
        lock(&self.state).writes.clone()
    }

    /// Creates files (and their parent directories). Panics for a relative path or a file
    /// used as a directory.
    pub fn seed<P: AsRef<str>, C: AsRef<[u8]>>(&self, files: impl IntoIterator<Item = (P, C)>) {
        for (path, content) in files {
            self.seed_file(path.as_ref(), content);
        }
    }

    /// Creates one file (and its parent directories); see [`seed`](Self::seed).
    pub fn seed_file(&self, path: &str, content: impl AsRef<[u8]>) {
        let loc = self.parse_or_panic(path, "seed");
        let mut state = lock(&self.state);
        self.ensure_dirs(&mut state, &loc.parent());
        self.put(
            &mut state,
            &loc,
            Content::File {
                data: content.as_ref().to_vec(),
                mode: 0o644,
            },
        );
    }

    /// Creates a directory and its parents, for test setup.
    pub fn seed_dir(&self, path: &str) {
        let loc = self.parse_or_panic(path, "seed_dir");
        let mut state = lock(&self.state);
        self.ensure_dirs(&mut state, &loc);
    }

    /// Creates a symbolic link at `path` to `target` (absolute, or relative to the link's
    /// directory).
    pub fn symlink(&self, path: &str, target: &str) {
        let loc = self.parse_or_panic(path, "symlink");
        let mut state = lock(&self.state);
        self.ensure_dirs(&mut state, &loc.parent());
        self.put(
            &mut state,
            &loc,
            Content::Symlink {
                target: target.to_owned(),
            },
        );
    }

    /// Sets the permission bits of an existing file; panics when `path` is not a file.
    pub fn chmod(&self, path: &str, mode: u32) {
        let mut state = lock(&self.state);
        let Ok(Resolved {
            key,
            entry:
                Some(Entry {
                    content: Content::File { .. },
                    ..
                }),
            ..
        }) = self.resolve(&state, path, true, 0)
        else {
            panic!("chmod: not a file: {path}");
        };
        if let Some(Entry {
            content: Content::File { mode: m, .. },
            ..
        }) = state.entries.get_mut(&key)
        {
            *m = mode;
        }
    }

    /// Makes the next call of `op` fail with `error` (queued: several calls fail in order).
    pub fn fail_next(&self, op: FileSystemOp, error: impl Into<ErrorLike>) {
        let error = error.into().into_error(&format!("fs.{}", op.as_str()));
        lock(&self.state)
            .failures
            .entry(op)
            .or_default()
            .push_back(error);
    }

    /// Content of a file (following links), or `None`; for assertions.
    pub fn peek(&self, path: &str) -> Option<Vec<u8>> {
        let state = lock(&self.state);
        match self.resolve(&state, path, true, 0) {
            Ok(Resolved {
                entry:
                    Some(Entry {
                        content: Content::File { data, .. },
                        ..
                    }),
                ..
            }) => Some(data),
            _ => None,
        }
    }

    /// UTF-8 content of a file (lossy), or `None`; for assertions.
    pub fn peek_text(&self, path: &str) -> Option<String> {
        self.peek(path)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// Every entry (native path and kind), sorted by path; for assertions.
    pub fn list(&self) -> Vec<FsListEntry> {
        let state = lock(&self.state);
        let mut out: Vec<FsListEntry> = state
            .entries
            .values()
            .map(|e| FsListEntry {
                path: self.format(&e.loc),
                kind: e.content.kind(),
            })
            .collect();
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    // --- operations -------------------------------------------------------------------------

    fn begin(state: &mut FsState, op: FileSystemOp, opts: &CallOptions) -> Result<()> {
        opts.cancel.check()?;
        match state.failures.get_mut(&op).and_then(VecDeque::pop_front) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn file_content(&self, op: FileSystemOp, path: &str, opts: &CallOptions) -> Result<Vec<u8>> {
        let mut state = lock(&self.state);
        Self::begin(&mut state, op, opts)?;
        let r = self.resolve(&state, path, true, 0)?;
        match r.entry {
            None if !r.loc.segs.is_empty() => Err(not_found(path)),
            Some(Entry {
                content: Content::File { data, .. },
                ..
            }) => Ok(data),
            _ => Err(io(path, "EISDIR", "Is a directory.")),
        }
    }

    fn do_write(&self, path: &str, data: &[u8], opts: &CallOptions) -> Result<()> {
        let mut state = lock(&self.state);
        Self::begin(&mut state, FileSystemOp::WriteFileAtomic, opts)?;
        let r = self.resolve(&state, path, true, 0)?;
        self.dir_check(&state, &r.loc.parent(), path)?;
        if r.loc.segs.is_empty()
            || matches!(
                r.entry,
                Some(Entry {
                    content: Content::Directory,
                    ..
                })
            )
        {
            return Err(io(path, "EISDIR", "Is a directory."));
        }
        let mode = match &r.entry {
            Some(Entry {
                content: Content::File { mode, .. },
                ..
            }) => *mode,
            _ => 0o644,
        };
        self.put(
            &mut state,
            &r.loc,
            Content::File {
                data: data.to_vec(),
                mode,
            },
        );
        let written = state
            .entries
            .get(&r.key)
            .map_or_else(|| self.format(&r.loc), |e| self.format(&e.loc));
        state.writes.push(written);
        Ok(())
    }

    fn do_stat(&self, path: &str, opts: &CallOptions) -> Result<Option<FileStat>> {
        let mut state = lock(&self.state);
        Self::begin(&mut state, FileSystemOp::Stat, opts)?;
        let r = match self.resolve(&state, path, true, 0) {
            Ok(r) => r,
            Err(e) if e.code() == ErrorCode::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if r.loc.segs.is_empty() {
            return Ok(Some(FileStat {
                kind: FileKind::Directory,
                size: 0,
                mtime_ms: 0,
                mode: 0o755,
                ino: 0,
            }));
        }
        Ok(r.entry.map(|e| match e.content {
            Content::File { data, mode } => FileStat {
                kind: FileKind::File,
                size: u64::try_from(data.len()).unwrap_or(u64::MAX),
                mtime_ms: e.mtime_ms,
                mode,
                ino: 0,
            },
            Content::Directory | Content::Symlink { .. } => FileStat {
                kind: FileKind::Directory,
                size: 0,
                mtime_ms: e.mtime_ms,
                mode: 0o755,
                ino: 0,
            },
        }))
    }

    fn do_read_dir(&self, path: &str, opts: &CallOptions) -> Result<Vec<DirEntry>> {
        let mut state = lock(&self.state);
        Self::begin(&mut state, FileSystemOp::ReadDir, opts)?;
        let r = self.resolve(&state, path, true, 0)?;
        self.dir_check(&state, &r.loc, path)?;
        let prefix = self.child_prefix(&r.loc);
        let depth = r.loc.segs.len() + 1;
        Ok(state
            .entries
            .iter()
            .filter(|(key, e)| key.starts_with(&prefix) && e.loc.segs.len() == depth)
            .map(|(_, e)| DirEntry {
                name: OsString::from(e.loc.segs[depth - 1].clone()),
                kind: e.content.kind(),
            })
            .collect())
    }

    fn do_mkdirp(&self, path: &str, opts: &CallOptions) -> Result<()> {
        let mut state = lock(&self.state);
        Self::begin(&mut state, FileSystemOp::Mkdirp, opts)?;
        let loc = self.parse(path).ok_or_else(|| invalid_path(path))?;
        for i in 1..=loc.segs.len() {
            let prefix = self.format(&loc.prefix(i));
            let r = self.resolve(&state, &prefix, true, 0)?;
            match r.entry {
                None => self.put(&mut state, &r.loc, Content::Directory),
                Some(Entry {
                    content: Content::Directory,
                    ..
                }) => {}
                Some(_) => return Err(io(path, "EEXIST", "A file is in the way.")),
            }
        }
        Ok(())
    }

    fn do_remove(&self, path: &str, recursive: bool, opts: &CallOptions) -> Result<()> {
        let mut state = lock(&self.state);
        Self::begin(&mut state, FileSystemOp::Remove, opts)?;
        let r = match self.resolve(&state, path, false, 0) {
            Ok(r) => r,
            Err(e) if e.code() == ErrorCode::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if r.loc.segs.is_empty() {
            return Err(io(path, "EPERM", "Cannot remove a root."));
        }
        if r.entry.is_none() {
            return Ok(());
        }
        let prefix = self.child_prefix(&r.loc);
        let children: Vec<String> = state
            .entries
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        if !children.is_empty() && !recursive {
            return Err(io(path, "ENOTEMPTY", "Directory not empty."));
        }
        for k in children {
            state.entries.remove(&k);
        }
        state.entries.remove(&r.key);
        Ok(())
    }

    fn do_realpath(&self, path: &str, opts: &CallOptions) -> Result<PathBuf> {
        let mut state = lock(&self.state);
        Self::begin(&mut state, FileSystemOp::Realpath, opts)?;
        let r = self.resolve(&state, path, true, 0)?;
        match r.entry {
            None if !r.loc.segs.is_empty() => Err(not_found(path)),
            Some(e) => Ok(PathBuf::from(self.format(&e.loc))),
            None => Ok(PathBuf::from(self.format(&r.loc))),
        }
    }

    fn do_rename(&self, from: &str, to: &str, opts: &CallOptions) -> Result<()> {
        let mut state = lock(&self.state);
        Self::begin(&mut state, FileSystemOp::Rename, opts)?;
        let src = self.resolve(&state, from, false, 0)?;
        if src.entry.is_none() {
            return Err(not_found(from));
        }
        let dst = self.resolve(&state, to, false, 0)?;
        self.dir_check(&state, &dst.loc.parent(), to)?;
        if dst.key != src.key
            && matches!(
                dst.entry,
                Some(Entry {
                    content: Content::Directory,
                    ..
                })
            )
        {
            return Err(io(to, "EISDIR", "Target is a directory."));
        }
        if dst.key == src.key {
            return Ok(());
        }
        let src_prefix = self.child_prefix(&src.loc);
        if dst.key.starts_with(&src_prefix) {
            return Err(io(to, "EINVAL", "Cannot move a directory into itself."));
        }
        let from_len = src.loc.segs.len();
        let moving: Vec<String> = state
            .entries
            .keys()
            .filter(|k| **k == src.key || k.starts_with(&src_prefix))
            .cloned()
            .collect();
        let moved: Vec<Entry> = moving
            .iter()
            .filter_map(|k| state.entries.remove(k))
            .collect();
        for e in moved {
            let mut segs = dst.loc.segs.clone();
            segs.extend_from_slice(&e.loc.segs[from_len..]);
            let loc = Location {
                root: dst.loc.root.clone(),
                segs,
            };
            let key = self.key_of(&loc);
            state.entries.insert(
                key,
                Entry {
                    loc,
                    content: e.content,
                    mtime_ms: e.mtime_ms,
                },
            );
        }
        Ok(())
    }

    fn do_exists(&self, path: &str, opts: &CallOptions) -> bool {
        let mut state = lock(&self.state);
        if Self::begin(&mut state, FileSystemOp::Exists, opts).is_err() {
            return false;
        }
        match self.resolve(&state, path, true, 0) {
            Ok(r) => r.entry.is_some() || r.loc.segs.is_empty(),
            Err(_) => false,
        }
    }

    // --- paths ------------------------------------------------------------------------------

    fn now(&self, state: &mut FsState) -> i64 {
        if let Some(clock) = &self.clock {
            i64::try_from(clock.now().as_millis()).unwrap_or(i64::MAX)
        } else {
            let t = state.tick;
            state.tick += 1;
            t
        }
    }

    fn parse(&self, path: &str) -> Option<Location> {
        if path.contains('\0') {
            return None;
        }
        // On a Windows host the code under test joins POSIX fake paths natively (`/o\d`), so
        // `\` is a separator there in POSIX mode too.
        let mut s: String = if self.windows || cfg!(windows) {
            path.replace('\\', "/")
        } else {
            path.to_owned()
        };
        let mut root = String::new();
        if self.windows {
            let b = s.as_bytes();
            let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/';
            if drive {
                root = s[..2].to_uppercase();
                s = s[2..].to_owned();
            } else {
                let rest = s.strip_prefix("//")?;
                let mut parts = rest.splitn(3, '/');
                let server = parts.next().filter(|s| !s.is_empty())?;
                let share = parts.next().filter(|s| !s.is_empty())?;
                root = format!("//{server}/{share}");
                let tail = parts.next().map(|t| format!("/{t}")).unwrap_or_default();
                s = if tail.is_empty() {
                    "/".to_owned()
                } else {
                    tail
                };
            }
        }
        if !s.starts_with('/') {
            return None;
        }
        let mut segs: Vec<String> = Vec::new();
        for part in s.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    segs.pop();
                }
                other => segs.push(other.to_owned()),
            }
        }
        Some(Location { root, segs })
    }

    fn parse_or_panic(&self, path: &str, what: &str) -> Location {
        self.parse(path)
            .unwrap_or_else(|| panic!("{what}: path must be absolute: {path}"))
    }

    fn format(&self, loc: &Location) -> String {
        if self.windows {
            format!("{}\\{}", loc.root.replace('/', "\\"), loc.segs.join("\\"))
        } else {
            format!("/{}", loc.segs.join("/"))
        }
    }

    fn key_of(&self, loc: &Location) -> String {
        let key = format!("{}/{}", loc.root, loc.segs.join("/"));
        if self.windows {
            key.to_lowercase()
        } else {
            key
        }
    }

    /// Prefix shared by the keys of every descendant of `loc`.
    fn child_prefix(&self, loc: &Location) -> String {
        let key = self.key_of(loc);
        if key.ends_with('/') {
            key
        } else {
            format!("{key}/")
        }
    }

    fn put(&self, state: &mut FsState, loc: &Location, content: Content) {
        let key = self.key_of(loc);
        let mtime_ms = self.now(state);
        // Keep the first spelling of a case-insensitive name, as NTFS does.
        let loc = state
            .entries
            .get(&key)
            .map_or_else(|| loc.clone(), |e| e.loc.clone());
        state.entries.insert(
            key,
            Entry {
                loc,
                content,
                mtime_ms,
            },
        );
    }

    fn ensure_dirs(&self, state: &mut FsState, loc: &Location) {
        for i in 1..=loc.segs.len() {
            let prefix = loc.prefix(i);
            match state.entries.get(&self.key_of(&prefix)) {
                None => self.put(state, &prefix, Content::Directory),
                Some(Entry {
                    content: Content::Directory,
                    ..
                }) => {}
                Some(_) => panic!("not a directory: {}", self.format(&prefix)),
            }
        }
    }

    /// `Ok` when `loc` is an existing directory (roots always are).
    fn dir_check(&self, state: &FsState, loc: &Location, path: &str) -> Result<()> {
        if loc.segs.is_empty() {
            return Ok(());
        }
        let formatted = self.format(loc);
        let r = self.resolve(state, &formatted, true, 0)?;
        match r.entry {
            None => Err(not_found(&formatted)),
            Some(Entry {
                content: Content::Directory,
                ..
            }) => Ok(()),
            Some(_) => Err(io(path, "ENOTDIR", "Not a directory.")),
        }
    }

    /// Resolves `path`, following links in intermediate components and, when `follow_last`, in
    /// the final one. A missing final component yields `entry: None`; a missing intermediate
    /// one is `NotFound`; a file used as a directory is `Io` (`ENOTDIR`).
    fn resolve(
        &self,
        state: &FsState,
        path: &str,
        follow_last: bool,
        depth: usize,
    ) -> Result<Resolved> {
        if depth > MAX_LINK_DEPTH {
            return Err(io(path, "ELOOP", "Too many levels of symbolic links."));
        }
        let loc = self.parse(path).ok_or_else(|| invalid_path(path))?;
        for i in 0..loc.segs.len() {
            let prefix = loc.prefix(i + 1);
            let key = self.key_of(&prefix);
            let last = i + 1 == loc.segs.len();
            let Some(e) = state.entries.get(&key) else {
                if last {
                    return Ok(Resolved {
                        loc,
                        key,
                        entry: None,
                    });
                }
                return Err(not_found(path));
            };
            if let Content::Symlink { target } = &e.content
                && (!last || follow_last)
            {
                let dir = loc.prefix(i);
                let target = if self.parse(target).is_none() {
                    let base = self.format(&dir);
                    let base = base.trim_end_matches(['\\', '/']);
                    format!("{base}/{target}")
                } else {
                    target.clone()
                };
                let rest = loc.segs[i + 1..].join("/");
                let next = if rest.is_empty() {
                    target
                } else {
                    format!("{target}/{rest}")
                };
                return self.resolve(state, &next, follow_last, depth + 1);
            }
            if !last && !matches!(e.content, Content::Directory) {
                return Err(io(path, "ENOTDIR", "Not a directory."));
            }
            if last {
                return Ok(Resolved {
                    loc: e.loc.clone(),
                    key,
                    entry: Some(e.clone()),
                });
            }
        }
        let key = self.key_of(&loc);
        Ok(Resolved {
            loc,
            key,
            entry: None,
        })
    }
}

fn text_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

impl FileSystemPort for InMemoryFileSystem {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        ready(self.file_content(FileSystemOp::ReadFile, &text_of(path), opts))
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        let result = self
            .file_content(FileSystemOp::ReadText, &text_of(path), opts)
            .map(|bytes| {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                text.strip_prefix('\u{feff}')
                    .map_or_else(|| text.clone(), str::to_owned)
            });
        ready(result)
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(self.do_write(&text_of(path), data, opts))
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        ready(self.do_stat(&text_of(path), opts))
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        ready(self.do_read_dir(&text_of(path), opts))
    }

    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        ready(self.do_mkdirp(&text_of(path), opts))
    }

    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(self.do_remove(&text_of(path), remove.recursive, opts))
    }

    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        ready(self.do_realpath(&text_of(path), opts))
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(self.do_rename(&text_of(from), &text_of(to), opts))
    }

    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        ready(self.do_exists(&text_of(path), opts))
    }
}

#[cfg(test)]
mod tests;
