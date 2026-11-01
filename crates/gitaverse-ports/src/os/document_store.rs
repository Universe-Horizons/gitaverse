//! Versioned document storage for settings, journals and caches (architecture.md §7). Port of
//! `packages/ports/src/os/document-store.ts`.
//!
//! Documents are JSON values addressed by a flat name (`settings`, `undo-journal/<repoId>`).

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Release, Result};
use serde_json::Value;

/// A stored document and its version (incremented on every successful write, starting at 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionedDocument {
    /// Untrusted JSON data: callers validate it (serde into a typed record) before use.
    pub doc: Value,
    /// The stored version.
    pub version: u64,
}

/// Persists JSON documents with optimistic concurrency and append-only line logs.
///
/// Names contain only `[A-Za-z0-9._/-]`, no `..` segments and no leading `/`; anything else is
/// `InvalidArgument`. Stores that write files make them readable by the user only (mode `0600`
/// on Unix): documents hold settings, journals and source-derived caches.
pub trait DocumentStorePort: Send + Sync {
    /// The document, `None` when it does not exist.
    ///
    /// # Errors
    ///
    /// `ParseError` when it is not valid JSON, `Io` on read failures, `InvalidArgument` for a
    /// bad name.
    fn read<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<VersionedDocument>>>;

    /// Writes `doc` atomically when the stored version equals `expected_version` (`None`: the
    /// document must not exist yet), and returns the new version.
    ///
    /// # Errors
    ///
    /// `Stale` when the stored version differs (another writer won), `InvalidArgument` for a
    /// bad name, `Io`.
    fn write<'a>(
        &'a self,
        name: &'a str,
        doc: &'a Value,
        expected_version: Option<u64>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u64>>;

    /// Calls `callback` after the document changed, including changes by other processes,
    /// until the returned handle is released.
    fn watch(&self, name: &str, callback: Box<dyn Fn() + Send + Sync>) -> Release;

    /// Appends one line to a line log, creating it when needed; the write is durable (synced)
    /// when it resolves.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when `line` contains `\n` or `\r`, `Io`.
    fn append_line<'a>(
        &'a self,
        name: &'a str,
        line: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Lines of a line log in append order; empty when it does not exist. A torn last line
    /// (crash during append) is dropped.
    ///
    /// # Errors
    ///
    /// `Io`, `InvalidArgument` for a bad name.
    fn read_lines<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>>;

    /// Deletes a document (not a line log); deleting a missing one succeeds. Rust addition for
    /// bounded caches (the analysis cache evicts entries).
    ///
    /// # Errors
    ///
    /// `Unsupported` from stores that cannot delete (the default), `InvalidArgument` for a bad
    /// name, `Io`.
    fn remove<'a>(&'a self, name: &'a str, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        let _ = (name, opts);
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "error.store.removeUnsupported",
                "This document store cannot delete documents.",
            ),
        ))))
    }
}
