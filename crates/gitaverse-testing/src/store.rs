//! In-memory [`DocumentStorePort`] with versioned writes and simulated external changes (port
//! of `store/in-memory-document-store.ts`).

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Release, Result};
use gitaverse_ports::{DocumentStorePort, VersionedDocument};
use serde_json::Value;

use crate::fault::ErrorLike;
use crate::internal::lock;

/// The methods of [`DocumentStorePort`] that [`InMemoryDocumentStore::fail_next`] can target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocumentStoreOp {
    /// `read`.
    Read,
    /// `write`.
    Write,
    /// `append_line`.
    AppendLine,
    /// `read_lines`.
    ReadLines,
    /// `remove` (Rust addition).
    Remove,
}

impl DocumentStoreOp {
    /// The TypeScript method name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::AppendLine => "appendLine",
            Self::ReadLines => "readLines",
            Self::Remove => "remove",
        }
    }
}

/// A successful write ([`InMemoryDocumentStore::writes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreWrite {
    /// Document name.
    pub name: String,
    /// The version written.
    pub version: u64,
}

struct Stored {
    /// Serialised JSON, so readers never share values with writers.
    json: String,
    version: u64,
}

type Watcher = (u64, Arc<dyn Fn() + Send + Sync>);

#[derive(Default)]
struct State {
    docs: HashMap<String, Stored>,
    logs: HashMap<String, Vec<String>>,
    /// Partial (torn) last line per log, dropped by `read_lines`.
    torn: HashMap<String, String>,
    watchers: HashMap<String, Vec<Watcher>>,
    failures: HashMap<DocumentStoreOp, VecDeque<AppError>>,
    writes: Vec<StoreWrite>,
}

/// Documents stored as JSON text: `read` returns a fresh value parsed from it.
///
/// Watchers are notified after a change, synchronously once the store's lock is released
/// (TypeScript notified in a microtask; Rust has no microtask queue). A callback may read or
/// write the store.
pub struct InMemoryDocumentStore {
    state: Arc<Mutex<State>>,
    next_watch: AtomicU64,
}

impl Default for InMemoryDocumentStore {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for InMemoryDocumentStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InMemoryDocumentStore")
            .field("documents", &lock(&self.state).docs.len())
            .finish_non_exhaustive()
    }
}

fn store_error(code: ErrorCode, key: &'static str, fallback: &'static str, name: &str) -> AppError {
    AppError::new(code, Message::new(key, fallback)).with_detail("name", name)
}

fn is_valid_name(name: &str) -> bool {
    let chars_ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'));
    chars_ok && !name.starts_with('/') && !name.split('/').any(|seg| seg == ".." || seg.is_empty())
}

impl InMemoryDocumentStore {
    /// An empty store.
    pub fn new() -> Self {
        Self {
            state: Arc::default(),
            next_watch: AtomicU64::new(0),
        }
    }

    /// Successful writes (`write` and external changes), in order.
    pub fn writes(&self) -> Vec<StoreWrite> {
        lock(&self.state).writes.clone()
    }

    /// Makes the next call of `op` fail with `error`.
    pub fn fail_next(&self, op: DocumentStoreOp, error: impl Into<ErrorLike>) {
        let error = error.into().into_error(&format!("store.{}", op.as_str()));
        lock(&self.state)
            .failures
            .entry(op)
            .or_default()
            .push_back(error);
    }

    /// The names of the stored documents, sorted.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = lock(&self.state).docs.keys().cloned().collect();
        names.sort();
        names
    }

    /// Current version of `name`, `None` when it does not exist.
    pub fn version(&self, name: &str) -> Option<u64> {
        lock(&self.state).docs.get(name).map(|d| d.version)
    }

    /// Stores raw text as a document (e.g. invalid JSON, to exercise `ParseError`).
    pub fn seed_raw(&self, name: &str, text: &str, version: u64) {
        lock(&self.state).docs.insert(
            name.to_owned(),
            Stored {
                json: text.to_owned(),
                version,
            },
        );
    }

    /// Another process changed (or with `None`, deleted) the document: the version is bumped
    /// and watchers are notified.
    pub fn simulate_external_change(&self, name: &str, doc: Option<&Value>) {
        {
            let mut state = lock(&self.state);
            match doc {
                None => {
                    state.docs.remove(name);
                }
                Some(doc) => {
                    let version = state.docs.get(name).map_or(0, |d| d.version) + 1;
                    state.docs.insert(
                        name.to_owned(),
                        Stored {
                            json: doc.to_string(),
                            version,
                        },
                    );
                    state.writes.push(StoreWrite {
                        name: name.to_owned(),
                        version,
                    });
                }
            }
        }
        self.notify(name);
    }

    /// Appends an unterminated fragment, as a crash during `append_line` would leave it.
    pub fn simulate_torn_line(&self, name: &str, fragment: &str) {
        lock(&self.state)
            .torn
            .insert(name.to_owned(), fragment.to_owned());
    }

    fn begin(state: &mut State, op: DocumentStoreOp, name: &str, opts: &CallOptions) -> Result<()> {
        opts.cancel.check()?;
        if !is_valid_name(name) {
            return Err(store_error(
                ErrorCode::InvalidArgument,
                "testing.store.name",
                "Invalid document name.",
                name,
            ));
        }
        match state.failures.get_mut(&op).and_then(VecDeque::pop_front) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn notify(&self, name: &str) {
        let callbacks: Vec<Arc<dyn Fn() + Send + Sync>> = lock(&self.state)
            .watchers
            .get(name)
            .map(|list| list.iter().map(|(_, cb)| Arc::clone(cb)).collect())
            .unwrap_or_default();
        for cb in callbacks {
            cb();
        }
    }

    fn do_read(&self, name: &str, opts: &CallOptions) -> Result<Option<VersionedDocument>> {
        let mut state = lock(&self.state);
        Self::begin(&mut state, DocumentStoreOp::Read, name, opts)?;
        let Some(stored) = state.docs.get(name) else {
            return Ok(None);
        };
        match serde_json::from_str::<Value>(&stored.json) {
            Ok(doc) => Ok(Some(VersionedDocument {
                doc,
                version: stored.version,
            })),
            Err(_) => Err(store_error(
                ErrorCode::ParseError,
                "testing.store.parse",
                "The stored document is not valid JSON.",
                name,
            )),
        }
    }

    fn do_write(
        &self,
        name: &str,
        doc: &Value,
        expected: Option<u64>,
        opts: &CallOptions,
    ) -> Result<u64> {
        let version = {
            let mut state = lock(&self.state);
            Self::begin(&mut state, DocumentStoreOp::Write, name, opts)?;
            let current = state.docs.get(name).map(|d| d.version);
            if current != expected {
                let as_detail = |v: Option<u64>| match v {
                    Some(v) => gitaverse_kernel::DetailValue::from(v),
                    None => gitaverse_kernel::DetailValue::Null,
                };
                return Err(store_error(
                    ErrorCode::Stale,
                    "testing.store.stale",
                    "The document was changed by another writer.",
                    name,
                )
                .with_detail("expectedVersion", as_detail(expected))
                .with_detail("currentVersion", as_detail(current)));
            }
            let version = current.unwrap_or(0) + 1;
            state.docs.insert(
                name.to_owned(),
                Stored {
                    json: doc.to_string(),
                    version,
                },
            );
            state.writes.push(StoreWrite {
                name: name.to_owned(),
                version,
            });
            version
        };
        self.notify(name);
        Ok(version)
    }

    fn do_append(&self, name: &str, line: &str, opts: &CallOptions) -> Result<()> {
        let mut state = lock(&self.state);
        Self::begin(&mut state, DocumentStoreOp::AppendLine, name, opts)?;
        if line.contains(['\n', '\r']) {
            return Err(store_error(
                ErrorCode::InvalidArgument,
                "testing.store.lineBreak",
                "A log line must not contain line breaks.",
                name,
            ));
        }
        // The next complete append supersedes a torn fragment (the real store truncates it
        // first).
        state.torn.remove(name);
        state
            .logs
            .entry(name.to_owned())
            .or_default()
            .push(line.to_owned());
        Ok(())
    }

    fn do_remove(&self, name: &str, opts: &CallOptions) -> Result<()> {
        let removed = {
            let mut state = lock(&self.state);
            Self::begin(&mut state, DocumentStoreOp::Remove, name, opts)?;
            state.docs.remove(name).is_some()
        };
        if removed {
            self.notify(name);
        }
        Ok(())
    }

    fn do_read_lines(&self, name: &str, opts: &CallOptions) -> Result<Vec<String>> {
        let mut state = lock(&self.state);
        Self::begin(&mut state, DocumentStoreOp::ReadLines, name, opts)?;
        Ok(state.logs.get(name).cloned().unwrap_or_default())
    }
}

impl DocumentStorePort for InMemoryDocumentStore {
    fn read<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<VersionedDocument>>> {
        Box::pin(std::future::ready(self.do_read(name, opts)))
    }

    fn write<'a>(
        &'a self,
        name: &'a str,
        doc: &'a Value,
        expected_version: Option<u64>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u64>> {
        Box::pin(std::future::ready(self.do_write(
            name,
            doc,
            expected_version,
            opts,
        )))
    }

    fn watch(&self, name: &str, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        // An entry per registration, so the same callback can be registered twice.
        let id = self.next_watch.fetch_add(1, Ordering::Relaxed);
        lock(&self.state)
            .watchers
            .entry(name.to_owned())
            .or_default()
            .push((id, Arc::from(callback)));
        let weak = Arc::downgrade(&self.state);
        let name = name.to_owned();
        Release::new(move || {
            if let Some(state) = weak.upgrade() {
                let removed: Vec<Watcher> = {
                    let mut state = lock(&state);
                    let list = state.watchers.entry(name).or_default();
                    let (removed, kept) = std::mem::take(list)
                        .into_iter()
                        .partition(|(i, _)| *i == id);
                    *list = kept;
                    removed
                };
                drop(removed);
            }
        })
    }

    fn remove<'a>(&'a self, name: &'a str, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        Box::pin(std::future::ready(self.do_remove(name, opts)))
    }

    fn append_line<'a>(
        &'a self,
        name: &'a str,
        line: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(std::future::ready(self.do_append(name, line, opts)))
    }

    fn read_lines<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(std::future::ready(self.do_read_lines(name, opts)))
    }
}

#[cfg(test)]
mod tests;
