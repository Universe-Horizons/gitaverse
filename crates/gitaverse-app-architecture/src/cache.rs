//! The cache of models by commit: documents under `architecture/` of the document store
//! (written `0600` by the file store), modelled on the analysis cache (ADR-0007).
//!
//! - `architecture/index`: the models with their sizes, least recently used first, and the
//!   stored ages answers, oldest first (the store cannot list, so `clear` finds every document
//!   through it).
//! - `architecture/m/<repoKey>-<oid>-<detectors>`: the model of one commit, with its author time.
//! - `architecture/ages/<repoKey>-<head>-<detectors>`: the ages answer for one HEAD commit.
//!
//! At most [`MAX_MODELS`] models and [`MAX_TOTAL_BYTES`] in all, least recently used evicted
//! first; a model above [`MAX_MODEL_BYTES`] is not cached. A document of another detectors
//! version is never returned: the version is part of each name and is checked again on read.

use std::sync::Arc;

use async_lock::Mutex;
use gitaverse_arch_detect::DETECTORS_VERSION;
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::DocumentStorePort;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::ArchModel;
use crate::records::Ages;

/// The most models kept.
pub(crate) const MAX_MODELS: usize = 60;
/// The most bytes of models kept, in all.
pub(crate) const MAX_TOTAL_BYTES: u64 = 24 * 1024 * 1024;
/// The largest model kept.
pub(crate) const MAX_MODEL_BYTES: u64 = 2 * 1024 * 1024;
/// The most ages answers kept.
pub(crate) const MAX_AGES: usize = 32;

const INDEX: &str = "architecture/index";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexDoc {
    /// Models, least recently used first.
    models: Vec<IndexEntry>,
    /// Ages answers, oldest first.
    ages: Vec<AgesEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexEntry {
    key: String,
    bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgesEntry {
    repo: String,
    head: String,
    detectors: u32,
}

/// The model of one commit, as cached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedModel {
    /// The detectors version that made it.
    pub(crate) detectors: u32,
    /// The commit.
    pub(crate) oid: String,
    /// The commit's author time, in Unix seconds.
    pub(crate) time: i64,
    /// The model.
    pub(crate) model: ArchModel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedAges {
    detectors: u32,
    ages: Ages,
}

fn model_key(repo_key: &str, oid: &str, detectors: u32) -> String {
    format!("{repo_key}-{oid}-{detectors}")
}

fn model_name(key: &str) -> String {
    format!("architecture/m/{key}")
}

fn ages_name(e: &AgesEntry) -> String {
    format!("architecture/ages/{}-{}-{}", e.repo, e.head, e.detectors)
}

/// The cache over a document store.
pub(crate) struct ModelCache {
    store: Arc<dyn DocumentStorePort>,
    lock: Mutex<()>,
}

impl ModelCache {
    /// A cache in `store`.
    pub(crate) fn new(store: Arc<dyn DocumentStorePort>) -> Self {
        Self {
            store,
            lock: Mutex::new(()),
        }
    }

    async fn read<T: DeserializeOwned + Default>(
        &self,
        name: &str,
        opts: &CallOptions,
    ) -> Result<(T, Option<u64>)> {
        match self.store.read(name, opts).await? {
            None => Ok((T::default(), None)),
            // A document this version cannot read is treated as absent (and rewritten).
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

    async fn write_index(
        &self,
        index: &IndexDoc,
        version: Option<u64>,
        opts: &CallOptions,
    ) -> Result<()> {
        let doc = serde_json::to_value(index).unwrap_or(Value::Null);
        self.write(INDEX, &doc, version, opts).await
    }

    /// The model of `oid` in the repository `repo_key`, made by this detectors version,
    /// refreshed in the LRU order.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn get(
        &self,
        repo_key: &str,
        oid: &str,
        opts: &CallOptions,
    ) -> Result<Option<CachedModel>> {
        let key = model_key(repo_key, oid, DETECTORS_VERSION);
        let _guard = self.lock.lock().await;
        let Some(doc) = self.store.read(&model_name(&key), opts).await? else {
            return Ok(None);
        };
        let Ok(cached) = serde_json::from_value::<CachedModel>(doc.doc) else {
            return Ok(None);
        };
        if cached.detectors != DETECTORS_VERSION
            || cached.model.detectors != DETECTORS_VERSION
            || cached.oid != oid
        {
            return Ok(None);
        }
        let (mut index, version) = self.read::<IndexDoc>(INDEX, opts).await?;
        if let Some(pos) = index.models.iter().position(|e| e.key == key) {
            let e = index.models.remove(pos);
            index.models.push(e);
            self.write_index(&index, version, opts).await?;
        }
        Ok(Some(cached))
    }

    /// Stores the model of `oid`, evicting the least recently used models beyond the limits.
    /// Answers whether it was stored: a model above [`MAX_MODEL_BYTES`] is not.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn put(
        &self,
        repo_key: &str,
        cached: &CachedModel,
        opts: &CallOptions,
    ) -> Result<bool> {
        let value = serde_json::to_value(cached).unwrap_or(Value::Null);
        let bytes = u64::try_from(value.to_string().len()).unwrap_or(u64::MAX);
        if bytes > MAX_MODEL_BYTES {
            tracing::debug!(bytes, "architecture: a model too large to cache");
            return Ok(false);
        }
        let key = model_key(repo_key, &cached.oid, cached.detectors);
        let _guard = self.lock.lock().await;
        let name = model_name(&key);
        let current = self.store.read(&name, opts).await?.map(|d| d.version);
        self.write(&name, &value, current, opts).await?;
        let (mut index, version) = self.read::<IndexDoc>(INDEX, opts).await?;
        index.models.retain(|e| e.key != key);
        index.models.push(IndexEntry { key, bytes });
        while index.models.len() > MAX_MODELS
            || index.models.iter().map(|e| e.bytes).sum::<u64>() > MAX_TOTAL_BYTES
        {
            let old = index.models.remove(0);
            self.store.remove(&model_name(&old.key), opts).await?;
        }
        self.write_index(&index, version, opts).await?;
        Ok(true)
    }

    /// The stored ages answer for `head` of the repository `repo_key`.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn ages(
        &self,
        repo_key: &str,
        head: &str,
        opts: &CallOptions,
    ) -> Result<Option<Ages>> {
        let entry = AgesEntry {
            repo: repo_key.to_owned(),
            head: head.to_owned(),
            detectors: DETECTORS_VERSION,
        };
        let Some(doc) = self.store.read(&ages_name(&entry), opts).await? else {
            return Ok(None);
        };
        Ok(serde_json::from_value::<CachedAges>(doc.doc)
            .ok()
            .filter(|c| c.detectors == DETECTORS_VERSION && c.ages.head == head)
            .map(|c| c.ages))
    }

    /// The HEAD commits of the ages answers stored for `repo_key` by this detectors version,
    /// newest stored first.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn ages_heads(
        &self,
        repo_key: &str,
        opts: &CallOptions,
    ) -> Result<Vec<String>> {
        let (index, _) = self.read::<IndexDoc>(INDEX, opts).await?;
        Ok(index
            .ages
            .iter()
            .rev()
            .filter(|e| e.repo == repo_key && e.detectors == DETECTORS_VERSION)
            .map(|e| e.head.clone())
            .collect())
    }

    /// Stores `ages` (for its own `head`), dropping the oldest answers beyond [`MAX_AGES`].
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn put_ages(
        &self,
        repo_key: &str,
        ages: &Ages,
        opts: &CallOptions,
    ) -> Result<()> {
        let entry = AgesEntry {
            repo: repo_key.to_owned(),
            head: ages.head.clone(),
            detectors: DETECTORS_VERSION,
        };
        let value = serde_json::to_value(CachedAges {
            detectors: DETECTORS_VERSION,
            ages: ages.clone(),
        })
        .unwrap_or(Value::Null);
        let _guard = self.lock.lock().await;
        let name = ages_name(&entry);
        let current = self.store.read(&name, opts).await?.map(|d| d.version);
        self.write(&name, &value, current, opts).await?;
        let (mut index, version) = self.read::<IndexDoc>(INDEX, opts).await?;
        index.ages.retain(|e| *e != entry);
        index.ages.push(entry);
        while index.ages.len() > MAX_AGES {
            let old = index.ages.remove(0);
            self.store.remove(&ages_name(&old), opts).await?;
        }
        self.write_index(&index, version, opts).await
    }

    /// How many models are cached.
    ///
    /// # Errors
    ///
    /// The store's errors.
    #[cfg(test)]
    pub(crate) async fn count(&self, opts: &CallOptions) -> Result<usize> {
        Ok(self.read::<IndexDoc>(INDEX, opts).await?.0.models.len())
    }

    /// Deletes every document of the cache: models, ages answers and the index.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn clear(&self, opts: &CallOptions) -> Result<()> {
        let _guard = self.lock.lock().await;
        let (index, _) = self.read::<IndexDoc>(INDEX, opts).await?;
        for e in &index.models {
            self.store.remove(&model_name(&e.key), opts).await?;
        }
        for e in &index.ages {
            self.store.remove(&ages_name(e), opts).await?;
        }
        self.store.remove(INDEX, opts).await
    }
}

/// The name of the cached model of `oid` (for tests that plant a document).
#[cfg(test)]
pub(crate) fn model_document(repo_key: &str, oid: &str, detectors: u32) -> String {
    model_name(&model_key(repo_key, oid, detectors))
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
