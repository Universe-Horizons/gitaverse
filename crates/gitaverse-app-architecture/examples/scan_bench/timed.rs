//! Counters around the other ports a scan uses: the blob port of the git engine (the reading of
//! a commit's files for a baseline) and the document store (the cache of models).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gitaverse_domain::{Blob, BlobInfo, RepoRelativePath, RepositoryInfo, Revspec, TreeEntry};
use gitaverse_kernel::{BoxFuture, CallOptions, Release, Result};
use gitaverse_ports::{
    BlobPort, BlobReadOptions, DocumentStorePort, TreeListing, VersionedDocument,
};
use serde_json::Value;

/// How many calls of one kind ran, how long they took in all and how many bytes they carried.
#[derive(Debug, Default)]
pub(crate) struct Tally {
    count: AtomicU64,
    nanos: AtomicU64,
    bytes: AtomicU64,
}

/// What a [`Tally`] counted since its last take.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Counted {
    pub(crate) count: u64,
    pub(crate) busy: Duration,
    pub(crate) bytes: u64,
}

impl Tally {
    fn add(&self, since: Instant, bytes: usize) {
        let nanos = u64::try_from(since.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.count.fetch_add(1, Ordering::SeqCst);
        self.nanos.fetch_add(nanos, Ordering::SeqCst);
        self.bytes
            .fetch_add(u64::try_from(bytes).unwrap_or(u64::MAX), Ordering::SeqCst);
    }

    /// What was counted since the last take (then starts again).
    pub(crate) fn take(&self) -> Counted {
        Counted {
            count: self.count.swap(0, Ordering::SeqCst),
            busy: Duration::from_nanos(self.nanos.swap(0, Ordering::SeqCst)),
            bytes: self.bytes.swap(0, Ordering::SeqCst),
        }
    }
}

/// An engine's blob port, counting its reads and its recursive tree listings.
pub(crate) struct Blobs {
    inner: Arc<dyn BlobPort>,
    /// `read`: one per file of a commit that the plan wants.
    pub(crate) reads: Tally,
    /// `ls_tree_recursive`: one per commit.
    pub(crate) lists: Tally,
}

impl Blobs {
    pub(crate) fn new(inner: Arc<dyn BlobPort>) -> Self {
        Self {
            inner,
            reads: Tally::default(),
            lists: Tally::default(),
        }
    }
}

impl BlobPort for Blobs {
    fn read<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        read: &'a BlobReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Blob>> {
        Box::pin(async move {
            let since = Instant::now();
            let result = self.inner.read(repo, rev, path, read, opts).await;
            let bytes = result.as_ref().map_or(0, |b| b.bytes.len());
            self.reads.add(since, bytes);
            result
        })
    }

    fn info<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BlobInfo>> {
        self.inner.info(repo, rev, path, opts)
    }

    fn ls_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: Option<&'a RepoRelativePath>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        self.inner.ls_tree(repo, rev, path, opts)
    }

    fn ls_tree_recursive<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        limit: Option<usize>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<TreeListing>> {
        Box::pin(async move {
            let since = Instant::now();
            let result = self.inner.ls_tree_recursive(repo, rev, limit, opts).await;
            let entries = result.as_ref().map_or(0, |l| l.entries.len());
            self.lists.add(since, entries);
            result
        })
    }
}

/// A document store, counting its reads and writes (and the bytes written).
pub(crate) struct Documents {
    inner: Arc<dyn DocumentStorePort>,
    /// `read`.
    pub(crate) reads: Tally,
    /// `write` and `remove`; the bytes are those of the JSON written.
    pub(crate) writes: Tally,
}

impl Documents {
    pub(crate) fn new(inner: Arc<dyn DocumentStorePort>) -> Self {
        Self {
            inner,
            reads: Tally::default(),
            writes: Tally::default(),
        }
    }
}

impl DocumentStorePort for Documents {
    fn read<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<VersionedDocument>>> {
        Box::pin(async move {
            let since = Instant::now();
            let result = self.inner.read(name, opts).await;
            self.reads.add(since, 0);
            result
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
            let since = Instant::now();
            let result = self.inner.write(name, doc, expected_version, opts).await;
            self.writes.add(since, doc.to_string().len());
            result
        })
    }

    fn watch(&self, name: &str, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        self.inner.watch(name, callback)
    }

    fn append_line<'a>(
        &'a self,
        name: &'a str,
        line: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.append_line(name, line, opts)
    }

    fn read_lines<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        self.inner.read_lines(name, opts)
    }

    fn remove<'a>(&'a self, name: &'a str, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let since = Instant::now();
            let result = self.inner.remove(name, opts).await;
            self.writes.add(since, 0);
            result
        })
    }
}
