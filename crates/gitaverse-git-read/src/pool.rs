//! [`ObjectPool`]: what the read engine needs from a `cat-file --batch-command` pool.
//!
//! TypeScript passes `CatFileBatchPool` instances and its tests subclass it (`ScriptedPool`).
//! In Rust [`CatFileBatchPool`] is a concrete struct of `gitaverse-git-exec`, so the engine
//! depends on this object-safe trait instead; the real pool implements it, and so does the
//! scripted pool of the `test_support` module.

use gitaverse_git_exec::{CatFileBatchPool, ObjectContent, ObjectInfo, ObjectReadOptions};
use gitaverse_kernel::{BoxFuture, CallOptions, Result};

/// Object lookups by name (`HEAD:path`, an object id, `v1^{tree}`...), as
/// [`CatFileBatchPool`] provides them.
pub trait ObjectPool: Send + Sync {
    /// Object id, type and size of `spec`.
    ///
    /// # Errors
    ///
    /// `NotFound` (missing object), `UnknownRevision` (ambiguous), `InvalidArgument`,
    /// `Cancelled`, `Timeout`, `Io` or `ParseError`, as [`CatFileBatchPool::info`].
    fn info<'a>(
        &'a self,
        spec: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ObjectInfo>>;

    /// Header and content of `spec`; objects above the pool's inline size are capped at
    /// `read.max_bytes`.
    ///
    /// # Errors
    ///
    /// The same errors as [`info`](Self::info).
    fn read<'a>(
        &'a self,
        spec: &'a str,
        read: ObjectReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ObjectContent>>;

    /// Stops the pool's processes. Idempotent.
    ///
    /// # Errors
    ///
    /// Whatever the implementation reports; the engine logs a failure and keeps disposing the
    /// other pools (the real pool never fails).
    fn dispose(&self) -> BoxFuture<'_, Result<()>>;
}

impl ObjectPool for CatFileBatchPool {
    fn info<'a>(
        &'a self,
        spec: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ObjectInfo>> {
        Box::pin(CatFileBatchPool::info(self, spec, opts))
    }

    fn read<'a>(
        &'a self,
        spec: &'a str,
        read: ObjectReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ObjectContent>> {
        Box::pin(CatFileBatchPool::read(self, spec, read, opts))
    }

    fn dispose(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            CatFileBatchPool::dispose(self).await;
            Ok(())
        })
    }
}
