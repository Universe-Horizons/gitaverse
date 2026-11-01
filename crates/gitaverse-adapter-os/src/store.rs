//! `DocumentStorePort` over JSON files (port of `store/json-file-document-store.ts`):
//! `<dir>/<name>.json` holds `{"version":n,"doc":...}` and `<dir>/<name>.jsonl` a line log.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Release, Result};
use gitaverse_ports::{
    DocumentStorePort, FileSystemPort, FileWatcherPort, RemoveOptions, VersionedDocument,
    WatchBatch, WatchWorktreeOptions,
};
use serde_json::Value;

use crate::fs::OsFileSystem;
use crate::internal::errors::invalid_argument;
use crate::internal::{current_dispatch, lock, with_dispatch};

/// True for a valid document or log name: `/`-separated segments of `[A-Za-z0-9._-]`, no `.`
/// or `..` segment, no leading or trailing `/`.
pub fn is_valid_document_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.ends_with('/') {
        return false;
    }
    name.split('/').all(|s| {
        s != "."
            && s != ".."
            && !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    })
}

fn invalid_name(name: &str) -> AppError {
    invalid_argument(
        "error.store.invalidName",
        "Invalid document name \"{name}\": use letters, digits, \".\", \"_\", \"-\" and \"/\" segments.",
        &[("name", name.into())],
    )
}

fn parse_error(name: &str, reason: &str) -> AppError {
    AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "error.store.corrupt",
            "The stored document \"{name}\" is unreadable: {reason}",
        )
        .with_param("name", name)
        .with_param("reason", reason),
    )
    .with_detail("name", name)
}

fn stale(name: &str, expected: Option<u64>, actual: Option<u64>) -> AppError {
    AppError::new(
        ErrorCode::Stale,
        Message::new(
            "error.store.stale",
            "The document \"{name}\" was changed by another writer.",
        )
        .with_param("name", name),
    )
    .with_detail("name", name)
    .with_detail("expectedVersion", expected)
    .with_detail("actualVersion", actual)
}

/// Parses the stored envelope.
fn decode_envelope(name: &str, text: &str) -> Result<VersionedDocument> {
    let parsed: Value = serde_json::from_str(text)
        .map_err(|e| parse_error(name, "not valid JSON").with_cause(&e))?;
    let Value::Object(mut object) = parsed else {
        return Err(parse_error(name, "not a document envelope"));
    };
    // JavaScript's safe integers: 1 ..= 2^53 - 1.
    let version = object
        .get("version")
        .and_then(Value::as_u64)
        .filter(|v| (1..=(1u64 << 53) - 1).contains(v))
        .ok_or_else(|| parse_error(name, "missing or invalid version"))?;
    let doc = object
        .remove("doc")
        .ok_or_else(|| parse_error(name, "missing doc"))?;
    Ok(VersionedDocument { doc, version })
}

/// Text up to and including the last LF (`""` when there is none).
fn complete_lines(text: &str) -> &str {
    text.rfind('\n')
        .and_then(|end| text.get(..=end))
        .unwrap_or("")
}

/// The document name a changed file belongs to, if any (temporary files, other files: none).
fn name_from_path(path: &Path, roots: &[PathBuf]) -> Option<String> {
    let p = path.to_string_lossy().replace('\\', "/");
    for root in roots {
        let mut prefix = root.to_string_lossy().replace('\\', "/");
        if !prefix.ends_with('/') {
            prefix.push('/');
        }
        let Some(rest) = p.strip_prefix(&prefix) else {
            continue;
        };
        let name = rest
            .strip_suffix(".jsonl")
            .or_else(|| rest.strip_suffix(".json"));
        if let Some(name) = name.filter(|n| is_valid_document_name(n)) {
            return Some(name.to_owned());
        }
    }
    None
}

type Listener = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct ExternalWatch {
    release: Option<Release>,
    cancelled: bool,
}

#[derive(Default)]
struct State {
    listeners: HashMap<String, Vec<(u64, Listener)>>,
    fingerprints: HashMap<String, String>,
    clean_logs: std::collections::HashSet<String>,
    external: Option<Arc<Mutex<ExternalWatch>>>,
}

struct Inner {
    dir: PathBuf,
    fs: Arc<dyn FileSystemPort>,
    /// The same file system as `fs` when it is an [`OsFileSystem`]: durable appends.
    appender: Option<Arc<OsFileSystem>>,
    watcher: Option<Arc<dyn FileWatcherPort>>,
    locks: Mutex<HashMap<String, Arc<async_lock::Mutex<()>>>>,
    state: Mutex<State>,
    next_listener: AtomicU64,
}

/// Versioned JSON documents and append-only line logs in a directory.
///
/// - Writes go through `write_file_atomic_private`, so a crash leaves the old or the new
///   document, and the file is readable by the user only (`0600` on Unix; documents hold
///   settings, journals and source-derived caches).
/// - `remove` deletes a document's file under its name's lock (Rust addition).
/// - Optimistic concurrency: `write` compares `expected_version` with the stored version under
///   a per-name lock (exact within this process; across processes the window is one read and a
///   rename).
/// - `append_line` is durable when it resolves (a synced append through [`OsFileSystem`]; with
///   another `FileSystemPort` the log is rewritten atomically). A torn last line left by a
///   crash is dropped by `read_lines` and cut off before the next append.
/// - `watch` notifies after writes through this store and, with a `FileWatcherPort`, after
///   external changes (de-duplicated by version and log size, so our own writes notify once).
///   External changes are checked on the `blocking` pool.
#[derive(Clone)]
pub struct JsonFileDocumentStore {
    inner: Arc<Inner>,
}

impl fmt::Debug for JsonFileDocumentStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonFileDocumentStore")
            .field("dir", &self.inner.dir)
            .field("durable_append", &self.inner.appender.is_some())
            .finish_non_exhaustive()
    }
}

impl JsonFileDocumentStore {
    /// A store in `dir` over any file system; line logs are appended by an atomic rewrite.
    pub fn new(
        dir: impl Into<PathBuf>,
        fs: Arc<dyn FileSystemPort>,
        watcher: Option<Arc<dyn FileWatcherPort>>,
    ) -> Self {
        Self::build(dir.into(), fs, None, watcher)
    }

    /// A store in `dir` over the OS file system, with durable (synced) appends.
    pub fn with_os_file_system(
        dir: impl Into<PathBuf>,
        fs: Arc<OsFileSystem>,
        watcher: Option<Arc<dyn FileWatcherPort>>,
    ) -> Self {
        let port: Arc<dyn FileSystemPort> = Arc::clone(&fs) as Arc<dyn FileSystemPort>;
        Self::build(dir.into(), port, Some(fs), watcher)
    }

    fn build(
        dir: PathBuf,
        fs: Arc<dyn FileSystemPort>,
        appender: Option<Arc<OsFileSystem>>,
        watcher: Option<Arc<dyn FileWatcherPort>>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                dir,
                fs,
                appender,
                watcher,
                locks: Mutex::new(HashMap::new()),
                state: Mutex::new(State::default()),
                next_listener: AtomicU64::new(0),
            }),
        }
    }

    fn base_path(&self, name: &str) -> PathBuf {
        let mut path = self.inner.dir.clone();
        for segment in name.split('/') {
            path.push(segment);
        }
        path
    }

    fn doc_path(&self, name: &str) -> PathBuf {
        let mut p = self.base_path(name).into_os_string();
        p.push(".json");
        PathBuf::from(p)
    }

    fn log_path(&self, name: &str) -> PathBuf {
        let mut p = self.base_path(name).into_os_string();
        p.push(".jsonl");
        PathBuf::from(p)
    }

    /// The per-name lock (operations on one name run one after the other).
    fn name_lock(&self, name: &str) -> Arc<async_lock::Mutex<()>> {
        let mut locks = lock(&self.inner.locks);
        locks.retain(|_, l| Arc::strong_count(l) > 1);
        Arc::clone(locks.entry(name.to_owned()).or_default())
    }

    async fn read_doc(&self, name: &str, opts: &CallOptions) -> Result<Option<VersionedDocument>> {
        match self.inner.fs.read_text(&self.doc_path(name), opts).await {
            Ok(text) => decode_envelope(name, &text).map(Some),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn read_log_text(&self, path: &Path, opts: &CallOptions) -> Result<String> {
        match self.inner.fs.read_text(path, opts).await {
            Ok(text) => Ok(text),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(String::new()),
            Err(e) => Err(e),
        }
    }

    async fn mkdir_parent(&self, path: &Path, opts: &CallOptions) -> Result<()> {
        match path.parent() {
            Some(parent) => self.inner.fs.mkdirp(parent, opts).await,
            None => Ok(()),
        }
    }

    /// Cuts a torn last line (no trailing LF) so the next append starts on a fresh line.
    async fn repair_torn_tail(&self, path: &Path, opts: &CallOptions) -> Result<()> {
        let text = self.read_log_text(path, opts).await?;
        if text.is_empty() || text.ends_with('\n') {
            return Ok(());
        }
        self.inner
            .fs
            .write_file_atomic(path, complete_lines(&text).as_bytes(), opts)
            .await
    }

    async fn fingerprint_of(&self, name: &str) -> String {
        let opts = CallOptions::default();
        let doc_part = match self.read_doc(name, &opts).await {
            Ok(doc) => format!("v{}", doc.map_or(0, |d| d.version)),
            Err(_) => "v?".to_owned(),
        };
        let log_part = match self.inner.fs.stat(&self.log_path(name), &opts).await {
            Ok(stat) => format!("l{}", stat.map_or(0, |s| s.size)),
            Err(_) => "l?".to_owned(),
        };
        format!("{doc_part}:{log_part}")
    }

    fn listeners_of(&self, name: &str) -> Vec<Listener> {
        lock(&self.inner.state)
            .listeners
            .get(name)
            .map(|l| l.iter().map(|(_, cb)| Arc::clone(cb)).collect())
            .unwrap_or_default()
    }

    fn has_listeners(&self, name: &str) -> bool {
        lock(&self.inner.state).listeners.contains_key(name)
    }

    /// Records our own change (called under the name's lock) and notifies listeners once.
    async fn changed(&self, name: &str) {
        if !self.has_listeners(name) {
            return;
        }
        let fingerprint = self.fingerprint_of(name).await;
        lock(&self.inner.state)
            .fingerprints
            .insert(name.to_owned(), fingerprint);
        for cb in self.listeners_of(name) {
            cb();
        }
    }

    fn ensure_external_watch(&self) {
        let Some(watcher) = self.inner.watcher.clone() else {
            return;
        };
        let external = {
            let mut state = lock(&self.inner.state);
            if state.external.is_some() {
                return;
            }
            let external = Arc::new(Mutex::new(ExternalWatch::default()));
            state.external = Some(Arc::clone(&external));
            external
        };
        let weak = Arc::downgrade(&self.inner);
        let dispatch = current_dispatch();
        blocking::unblock(move || {
            with_dispatch(&dispatch, || {
                futures_lite::future::block_on(start_external(weak, watcher, external));
            });
        })
        .detach();
    }

    fn stop_external_watch(&self) {
        let external = lock(&self.inner.state).external.take();
        if let Some(external) = external {
            let release = {
                let mut e = lock(&external);
                e.cancelled = true;
                e.release.take()
            };
            drop(release);
        }
    }

    async fn on_external(&self, batch: WatchBatch, roots: &[PathBuf]) {
        let mut candidates: Vec<String> = Vec::new();
        {
            let state = lock(&self.inner.state);
            if batch.overflow {
                candidates.extend(state.listeners.keys().cloned());
            } else {
                for p in &batch.paths {
                    if let Some(name) = name_from_path(p, roots)
                        && state.listeners.contains_key(&name)
                        && !candidates.contains(&name)
                    {
                        candidates.push(name);
                    }
                }
            }
        }
        for name in candidates {
            // Under the name's lock: an echo of our own write sees the fingerprint it set.
            let name_lock = self.name_lock(&name);
            let _guard = name_lock.lock().await;
            let fingerprint = self.fingerprint_of(&name).await;
            let notify = {
                let mut state = lock(&self.inner.state);
                if !state.listeners.contains_key(&name)
                    || state.fingerprints.get(&name) == Some(&fingerprint)
                {
                    false
                } else {
                    state.fingerprints.insert(name.clone(), fingerprint);
                    true
                }
            };
            if notify {
                for cb in self.listeners_of(&name) {
                    cb();
                }
            }
        }
    }
}

async fn start_external(
    weak: Weak<Inner>,
    watcher: Arc<dyn FileWatcherPort>,
    external: Arc<Mutex<ExternalWatch>>,
) {
    let cancelled = || lock(&external).cancelled;
    let Some(inner) = weak.upgrade() else {
        return;
    };
    let store = JsonFileDocumentStore { inner };
    let opts = CallOptions::default();
    let dir = store.inner.dir.clone();
    if store.inner.fs.mkdirp(&dir, &opts).await.is_err() || cancelled() {
        return;
    }
    let mut roots = vec![dir.clone()];
    if let Ok(real) = store.inner.fs.realpath(&dir, &opts).await
        && real != dir
    {
        roots.push(real);
    }
    drop(store);
    let callback_weak = weak.clone();
    let dispatch = current_dispatch();
    let callback = Box::new(move |batch: WatchBatch| {
        let Some(inner) = callback_weak.upgrade() else {
            return;
        };
        let store = JsonFileDocumentStore { inner };
        let roots = roots.clone();
        let dispatch = dispatch.clone();
        blocking::unblock(move || {
            with_dispatch(&dispatch, || {
                futures_lite::future::block_on(store.on_external(batch, &roots));
            });
        })
        .detach();
    });
    let watch_options = WatchWorktreeOptions::default();
    let Ok(release) = watcher
        .watch_worktree(&dir, &watch_options, callback, &opts)
        .await
    else {
        return;
    };
    let mut e = lock(&external);
    if e.cancelled {
        drop(e);
        drop(release);
    } else {
        e.release = Some(release);
    }
}

impl DocumentStorePort for JsonFileDocumentStore {
    fn read<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<VersionedDocument>>> {
        Box::pin(async move {
            if !is_valid_document_name(name) {
                return Err(invalid_name(name));
            }
            self.read_doc(name, opts).await
        })
    }

    fn write<'a>(
        &'a self,
        name: &'a str,
        doc: &'a Value,
        expected_version: Option<u64>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u64>> {
        Box::pin(async move {
            if !is_valid_document_name(name) {
                return Err(invalid_name(name));
            }
            let encoded = doc.to_string();
            let name_lock = self.name_lock(name);
            let _guard = name_lock.lock().await;
            let actual = self.read_doc(name, opts).await?.map(|d| d.version);
            if actual != expected_version {
                return Err(stale(name, expected_version, actual));
            }
            let version = actual.unwrap_or(0) + 1;
            let path = self.doc_path(name);
            self.mkdir_parent(&path, opts).await?;
            let envelope = format!("{{\"version\":{version},\"doc\":{encoded}}}\n");
            self.inner
                .fs
                .write_file_atomic_private(&path, envelope.as_bytes(), opts)
                .await?;
            self.changed(name).await;
            Ok(version)
        })
    }

    /// Calls `callback` after `name` (document or line log) changed, until the handle is
    /// released. An invalid name is a caller defect: it is logged and the handle watches
    /// nothing (TypeScript threw).
    fn watch(&self, name: &str, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        if !is_valid_document_name(name) {
            tracing::error!(name, "watch: invalid document name");
            return Release::noop();
        }
        let id = self.inner.next_listener.fetch_add(1, Ordering::Relaxed);
        let first = {
            let mut state = lock(&self.inner.state);
            let list = state.listeners.entry(name.to_owned()).or_default();
            list.push((id, Arc::from(callback)));
            list.len() == 1
        };
        if first {
            let store = self.clone();
            let owned = name.to_owned();
            let dispatch = current_dispatch();
            blocking::unblock(move || {
                with_dispatch(&dispatch, || {
                    let fingerprint = futures_lite::future::block_on(store.fingerprint_of(&owned));
                    let mut state = lock(&store.inner.state);
                    if state.listeners.contains_key(&owned) {
                        state.fingerprints.entry(owned).or_insert(fingerprint);
                    }
                });
            })
            .detach();
        }
        self.ensure_external_watch();
        let weak = Arc::downgrade(&self.inner);
        let name = name.to_owned();
        Release::new(move || {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let store = JsonFileDocumentStore { inner };
            let (removed, none_left) = {
                let mut state = lock(&store.inner.state);
                let mut removed = Vec::new();
                if let Some(list) = state.listeners.get_mut(&name) {
                    let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(list)
                        .into_iter()
                        .partition(|(i, _)| *i == id);
                    *list = kept;
                    removed = gone;
                    if list.is_empty() {
                        state.listeners.remove(&name);
                        state.fingerprints.remove(&name);
                    }
                }
                (removed, state.listeners.is_empty())
            };
            drop(removed);
            if none_left {
                store.stop_external_watch();
            }
        })
    }

    fn remove<'a>(&'a self, name: &'a str, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if !is_valid_document_name(name) {
                return Err(invalid_name(name));
            }
            let name_lock = self.name_lock(name);
            let _guard = name_lock.lock().await;
            let path = self.doc_path(name);
            let existed = self.inner.fs.exists(&path, opts).await;
            self.inner
                .fs
                .remove(&path, &RemoveOptions::default(), opts)
                .await?;
            if existed {
                self.changed(name).await;
            }
            Ok(())
        })
    }

    fn append_line<'a>(
        &'a self,
        name: &'a str,
        line: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if !is_valid_document_name(name) {
                return Err(invalid_name(name));
            }
            if line.contains(['\r', '\n']) {
                return Err(invalid_argument(
                    "error.store.lineBreak",
                    "A log line must not contain line breaks.",
                    &[],
                ));
            }
            let name_lock = self.name_lock(name);
            let _guard = name_lock.lock().await;
            let path = self.log_path(name);
            self.mkdir_parent(&path, opts).await?;
            if let Some(appender) = &self.inner.appender {
                let clean = lock(&self.inner.state).clean_logs.contains(name);
                if !clean {
                    self.repair_torn_tail(&path, opts).await?;
                    lock(&self.inner.state).clean_logs.insert(name.to_owned());
                }
                appender
                    .append_file(&path, format!("{line}\n").as_bytes(), opts)
                    .await?;
            } else {
                let existing = self.read_log_text(&path, opts).await?;
                let text = format!("{}{line}\n", complete_lines(&existing));
                self.inner
                    .fs
                    .write_file_atomic(&path, text.as_bytes(), opts)
                    .await?;
            }
            self.changed(name).await;
            Ok(())
        })
    }

    fn read_lines<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(async move {
            if !is_valid_document_name(name) {
                return Err(invalid_name(name));
            }
            let text = self.read_log_text(&self.log_path(name), opts).await?;
            let complete = complete_lines(&text);
            let Some(body) = complete.strip_suffix('\n') else {
                return Ok(Vec::new());
            };
            Ok(body.split('\n').map(str::to_owned).collect())
        })
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
