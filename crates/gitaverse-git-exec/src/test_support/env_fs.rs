//! `FakeEnv` and `InMemoryFileSystem` (port of the `@gitaverse/testing` fakes, as far as the
//! locator uses them).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    DirEntry, EnvPort, FileKind, FileStat, FileSystemPort, PathSeparator, Platform, RemoveOptions,
};

use crate::exec::lock;

/// A fixed environment.
#[derive(Debug, Clone)]
pub(crate) struct FakeEnv {
    platform: Platform,
    cpu_count: usize,
    vars: BTreeMap<String, String>,
    home: PathBuf,
}

impl Default for FakeEnv {
    fn default() -> Self {
        Self {
            platform: Platform::Linux,
            cpu_count: 4,
            vars: BTreeMap::new(),
            home: PathBuf::from("/home/test"),
        }
    }
}

impl FakeEnv {
    pub(crate) fn new(platform: Platform, vars: &[(&str, &str)]) -> Self {
        Self {
            platform,
            vars: vars
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            ..Self::default()
        }
    }

    pub(crate) fn with_cpus(platform: Platform, cpu_count: usize) -> Self {
        Self {
            platform,
            cpu_count,
            ..Self::default()
        }
    }
}

impl EnvPort for FakeEnv {
    fn platform(&self) -> Platform {
        self.platform
    }

    fn cpu_count(&self) -> usize {
        self.cpu_count
    }

    fn get(&self, name: &str) -> Option<String> {
        if self.platform == Platform::Win32 {
            return self
                .vars
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.clone());
        }
        self.vars.get(name).cloned()
    }

    fn home_dir(&self) -> &Path {
        &self.home
    }

    fn app_data_dir(&self) -> &Path {
        &self.home
    }

    fn tmp_dir(&self) -> &Path {
        &self.home
    }

    fn path_separator(&self) -> PathSeparator {
        self.platform.path_separator()
    }

    fn inherited(&self) -> &BTreeMap<String, String> {
        &self.vars
    }
}

#[derive(Default)]
struct FsState {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeSet<String>,
    failures: Vec<(&'static str, ErrorCode)>,
}

/// An in-memory file system (read side).
#[derive(Default)]
pub(crate) struct InMemoryFileSystem {
    windows: bool,
    state: Mutex<FsState>,
}

fn fs_error(code: ErrorCode) -> AppError {
    AppError::new(code, Message::new("test.fs", "fake file system error"))
}

impl InMemoryFileSystem {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn windows() -> Self {
        Self {
            windows: true,
            state: Mutex::default(),
        }
    }

    fn key(&self, path: &str) -> String {
        if self.windows {
            path.replace('/', "\\").to_lowercase()
        } else {
            path.to_owned()
        }
    }

    fn sep(&self) -> char {
        if self.windows { '\\' } else { '/' }
    }

    fn add_parents(&self, state: &mut FsState, key: &str) {
        let mut current = key;
        while let Some(at) = current.rfind(self.sep()) {
            current = &current[..at];
            if current.is_empty() {
                break;
            }
            state.dirs.insert(current.to_owned());
        }
    }

    pub(crate) fn seed(&self, files: &[(&str, &[u8])]) {
        let mut state = lock(&self.state);
        for (path, content) in files {
            let key = self.key(path);
            self.add_parents(&mut state, &key);
            state.files.insert(key, content.to_vec());
        }
    }

    pub(crate) fn seed_dir(&self, path: &str) {
        let mut state = lock(&self.state);
        let key = self.key(path);
        self.add_parents(&mut state, &key);
        state.dirs.insert(key);
    }

    /// Makes the next `op` (`stat`, `readFile`) fail with `code`.
    pub(crate) fn fail_next(&self, op: &'static str, code: ErrorCode) {
        lock(&self.state).failures.push((op, code));
    }

    fn take_failure(&self, op: &str) -> Option<AppError> {
        let mut state = lock(&self.state);
        let at = state.failures.iter().position(|(o, _)| *o == op)?;
        Some(fs_error(state.failures.remove(at).1))
    }

    fn stat_now(&self, path: &Path) -> Option<FileStat> {
        let key = self.key(&path.to_string_lossy());
        let state = lock(&self.state);
        if let Some(content) = state.files.get(&key) {
            return Some(FileStat {
                kind: FileKind::File,
                size: u64::try_from(content.len()).unwrap_or(u64::MAX),
                mtime_ms: 0,
                mode: 0o644,
                ino: 0,
            });
        }
        state.dirs.contains(&key).then_some(FileStat {
            kind: FileKind::Directory,
            size: 0,
            mtime_ms: 0,
            mode: 0o755,
            ino: 0,
        })
    }

    fn read_now(&self, path: &Path) -> Result<Vec<u8>> {
        if let Some(e) = self.take_failure("readFile") {
            return Err(e);
        }
        let key = self.key(&path.to_string_lossy());
        lock(&self.state)
            .files
            .get(&key)
            .cloned()
            .ok_or_else(|| fs_error(ErrorCode::NotFound))
    }
}

fn unsupported<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T>> {
    Box::pin(std::future::ready(Err(fs_error(ErrorCode::Unsupported))))
}

impl FileSystemPort for InMemoryFileSystem {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(std::future::ready(self.read_now(path)))
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        let r = self
            .read_now(path)
            .map(|b| String::from_utf8_lossy(&b).into_owned());
        Box::pin(std::future::ready(r))
    }

    fn write_file_atomic<'a>(
        &'a self,
        _path: &'a Path,
        _data: &'a [u8],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        let r = match self.take_failure("stat") {
            Some(e) => Err(e),
            None => Ok(self.stat_now(path)),
        };
        Box::pin(std::future::ready(r))
    }

    fn read_dir<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        unsupported()
    }

    fn mkdirp<'a>(&'a self, _path: &'a Path, _opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn remove<'a>(
        &'a self,
        _path: &'a Path,
        _remove: &'a RemoveOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn realpath<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        unsupported()
    }

    fn rename<'a>(
        &'a self,
        _from: &'a Path,
        _to: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn exists<'a>(&'a self, path: &'a Path, _opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        Box::pin(std::future::ready(self.stat_now(path).is_some()))
    }
}
