//! The cache of paid flows results: documents under `architecture/flows/` of the document store.
//!
//! - `architecture/flows/index`: the results with their repository, size and date, least
//!   recently used first (the store cannot list, so `clear` finds every document through it).
//! - `architecture/flows/r/<key>`: one result.
//!
//! At most [`MAX_RESULTS`] results and [`MAX_TOTAL_BYTES`] in all, least recently used evicted
//! first; a result larger than the whole budget is not kept. A result of another prompt version
//! is never returned.

use std::sync::Arc;

use async_lock::Mutex;
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::DocumentStorePort;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::flows::{FLOWS_PROMPT_VERSION, FlowsResult};

/// The most results kept.
pub(crate) const MAX_RESULTS: usize = 20;
/// The most bytes of results kept, in all.
pub(crate) const MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024;

const INDEX: &str = "architecture/flows/index";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexDoc {
    /// Results, least recently used first.
    results: Vec<IndexEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexEntry {
    key: String,
    repo: String,
    bytes: u64,
    made_at_ms: i64,
}

/// One stored result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Stored {
    /// The prompt version that made it.
    pub(crate) version: u32,
    /// The repository key.
    pub(crate) repo: String,
    /// When it was made (ms since the epoch).
    pub(crate) made_at_ms: i64,
    /// The result.
    pub(crate) result: FlowsResult,
}

fn result_name(key: &str) -> String {
    format!("architecture/flows/r/{key}")
}

/// The cache over a document store.
pub(crate) struct FlowsCache {
    store: Arc<dyn DocumentStorePort>,
    lock: Mutex<()>,
}

impl FlowsCache {
    /// A cache in `store`.
    pub(crate) fn new(store: Arc<dyn DocumentStorePort>) -> Self {
        Self {
            store,
            lock: Mutex::new(()),
        }
    }

    async fn index(&self, opts: &CallOptions) -> Result<(IndexDoc, Option<u64>)> {
        match self.store.read(INDEX, opts).await? {
            None => Ok((IndexDoc::default(), None)),
            // An index this version cannot read is treated as absent (and rewritten).
            Some(d) => Ok((
                serde_json::from_value(d.doc).unwrap_or_default(),
                Some(d.version),
            )),
        }
    }

    async fn write(
        &self,
        name: &str,
        doc: &Value,
        version: Option<u64>,
        opts: &CallOptions,
    ) -> Result<()> {
        match self.store.write(name, doc, version, opts).await {
            Ok(_) => Ok(()),
            // Another writer won: write over its version (the cache is best effort, and every
            // lookup tolerates a missing entry).
            Err(e) if e.code() == ErrorCode::Stale => {
                let current = self.store.read(name, opts).await?.map(|d| d.version);
                self.store.write(name, doc, current, opts).await.map(|_| ())
            }
            Err(e) => Err(e),
        }
    }

    async fn read_result(&self, key: &str, opts: &CallOptions) -> Result<Option<Stored>> {
        let Some(doc) = self.store.read(&result_name(key), opts).await? else {
            return Ok(None);
        };
        Ok(serde_json::from_value::<Stored>(doc.doc)
            .ok()
            .filter(|s| s.version == FLOWS_PROMPT_VERSION && s.result.result_key == key))
    }

    /// The result stored under `key`, refreshed in the LRU order.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn get(&self, key: &str, opts: &CallOptions) -> Result<Option<Stored>> {
        let _guard = self.lock.lock().await;
        let Some(stored) = self.read_result(key, opts).await? else {
            return Ok(None);
        };
        let (mut index, version) = self.index(opts).await?;
        if let Some(pos) = index.results.iter().position(|e| e.key == key) {
            let e = index.results.remove(pos);
            index.results.push(e);
            let doc = serde_json::to_value(&index).unwrap_or(Value::Null);
            self.write(INDEX, &doc, version, opts).await?;
        }
        Ok(Some(stored))
    }

    /// True when a result is stored under `key` (the LRU order is left alone).
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn contains(&self, key: &str, opts: &CallOptions) -> Result<bool> {
        Ok(self.read_result(key, opts).await?.is_some())
    }

    /// The newest result made for the repository `repo`.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn newest(&self, repo: &str, opts: &CallOptions) -> Result<Option<Stored>> {
        let (index, _) = self.index(opts).await?;
        let mut entries: Vec<&IndexEntry> =
            index.results.iter().filter(|e| e.repo == repo).collect();
        // Newest first; of two made at the same time, the one stored later.
        entries.reverse();
        entries.sort_by_key(|e| std::cmp::Reverse(e.made_at_ms));
        for e in entries {
            if let Some(stored) = self.read_result(&e.key, opts).await? {
                return Ok(Some(stored));
            }
        }
        Ok(None)
    }

    /// Stores `stored`, evicting the least recently used results beyond the limits. Answers
    /// whether it was stored: a result larger than [`MAX_TOTAL_BYTES`] is not.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn put(&self, stored: &Stored, opts: &CallOptions) -> Result<bool> {
        let value = serde_json::to_value(stored).unwrap_or(Value::Null);
        let bytes = u64::try_from(value.to_string().len()).unwrap_or(u64::MAX);
        if bytes > MAX_TOTAL_BYTES {
            tracing::debug!(bytes, "architecture: a flows result too large to cache");
            return Ok(false);
        }
        let key = stored.result.result_key.clone();
        let _guard = self.lock.lock().await;
        let name = result_name(&key);
        let current = self.store.read(&name, opts).await?.map(|d| d.version);
        self.write(&name, &value, current, opts).await?;
        let (mut index, version) = self.index(opts).await?;
        index.results.retain(|e| e.key != key);
        index.results.push(IndexEntry {
            key,
            repo: stored.repo.clone(),
            bytes,
            made_at_ms: stored.made_at_ms,
        });
        while index.results.len() > MAX_RESULTS
            || index.results.iter().map(|e| e.bytes).sum::<u64>() > MAX_TOTAL_BYTES
        {
            let old = index.results.remove(0);
            self.store.remove(&result_name(&old.key), opts).await?;
        }
        let doc = serde_json::to_value(&index).unwrap_or(Value::Null);
        self.write(INDEX, &doc, version, opts).await?;
        Ok(true)
    }

    /// How many results are stored.
    ///
    /// # Errors
    ///
    /// The store's errors.
    #[cfg(test)]
    pub(crate) async fn count(&self, opts: &CallOptions) -> Result<usize> {
        Ok(self.index(opts).await?.0.results.len())
    }

    /// Deletes every result and the index.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn clear(&self, opts: &CallOptions) -> Result<()> {
        let _guard = self.lock.lock().await;
        let (index, _) = self.index(opts).await?;
        for e in &index.results {
            self.store.remove(&result_name(&e.key), opts).await?;
        }
        self.store.remove(INDEX, opts).await
    }
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
