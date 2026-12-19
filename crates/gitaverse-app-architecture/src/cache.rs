//! The cache of models by commit and of the last model of each working folder: documents under
//! `architecture/` of the document store (written `0600` by the file store), modelled on the
//! analysis cache (ADR-0007).
//!
//! - `architecture/index`: the models with their sizes, least recently used first, and the
//!   stored ages answers, oldest first (the store cannot list, so `clear` finds every document
//!   through it).
//! - `architecture/m/<repoKey>-<oid>-<detectors>`: the model of one commit, with its author time.
//! - `architecture/ages/<repoKey>-<head>-<detectors>`: the ages answer for one HEAD commit.
//! - `architecture/folders`: the folder entries with their sizes, the oldest first. It is a
//!   document of its own so that a build that does not know folder entries, which rewrites
//!   `architecture/index` without the fields it does not know, never loses track of them.
//! - `architecture/w/<folderKey>-<shape>-<detectors>`: the last model of one working folder
//!   ([`folder_key`]) read in one way (a repository's full read, a folder's full read, a quick
//!   summary), with the fingerprint of the scan that made it and the number of files it kept.
//!   The model only: never a file's content.
//!
//! At most [`MAX_MODELS`] models and [`MAX_TOTAL_BYTES`] in all, least recently used evicted
//! first; a model above [`MAX_MODEL_BYTES`] is not cached. At most [`MAX_FOLDERS`] folder
//! entries and [`MAX_FOLDER_BYTES`] in all, least recently used evicted first, approximately: a
//! hit writes nothing, and the entries hit since `architecture/folders` was last written become
//! the newest when it is written next (by a store, the only time an entry is evicted), so the
//! folder home's summaries of folders that did not change write nothing. An entry above
//! [`MAX_FOLDER_MODEL_BYTES`] is not kept. A document of another detectors version is never
//! returned: the version is part of each name and is checked again on read.
//!
//! Every document is named in its list (`architecture/index`, `architecture/folders`) before it
//! is written, and removed before it leaves its list, so whatever step fails or is stopped,
//! `clear` finds every document there is; a list may name a document that is gone, which every
//! lookup takes as absent.

use std::sync::Arc;

use async_lock::Mutex;
use gitaverse_app_analysis::sha256_hex;
use gitaverse_arch_detect::{Budget, DETECTORS_VERSION};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::DocumentStorePort;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::ArchModel;
use crate::paths::Root;
use crate::records::Ages;
use crate::walk::Limits;

/// The most models kept.
pub(crate) const MAX_MODELS: usize = 60;
/// The most bytes of models kept, in all.
pub(crate) const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
/// The largest model kept, as JSON. A large repository's model is several MiB (3.8 MiB
/// measured); one that is not kept is discovered again after every scan.
pub(crate) const MAX_MODEL_BYTES: u64 = 8 * 1024 * 1024;
/// The most ages answers kept.
pub(crate) const MAX_AGES: usize = 32;
/// The most folder entries kept.
pub(crate) const MAX_FOLDERS: usize = 256;
/// The most bytes of folder entries kept, in all.
pub(crate) const MAX_FOLDER_BYTES: u64 = 64 * 1024 * 1024;
/// The largest folder entry kept, as JSON.
pub(crate) const MAX_FOLDER_MODEL_BYTES: u64 = 8 * 1024 * 1024;

const INDEX: &str = "architecture/index";
const FOLDERS: &str = "architecture/folders";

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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FoldersDoc {
    /// Folder entries, the oldest first.
    entries: Vec<IndexEntry>,
}

/// The last model of one working folder, as stored.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FolderEntry {
    /// The detectors version that made it.
    detectors: u32,
    /// The fingerprint of the scan that made it.
    fingerprint: String,
    /// How many files that scan kept.
    files_kept: u32,
    /// The model, redacted.
    model: ArchModel,
}

/// A [`FolderEntry`] to store, by reference.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderEntryRef<'a> {
    detectors: u32,
    fingerprint: &'a str,
    files_kept: u32,
    model: &'a ArchModel,
}

/// What [`ModelCache::folder`] found for a working folder.
#[derive(Debug, Default)]
pub(crate) struct FolderLookup {
    /// The model and the number of files its scan kept, when the entry matches.
    pub(crate) hit: Option<(u32, ArchModel)>,
    /// The version of the entry's document, matching or not (`None`: there is none), which the
    /// store after a miss writes over ([`ModelCache::put_folder`]).
    pub(crate) version: Option<u64>,
}

/// Counts the bytes written to it.
#[derive(Default)]
struct Counted(u64);

impl std::io::Write for Counted {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .saturating_add(u64::try_from(buf.len()).unwrap_or(u64::MAX));
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The length of `value` as JSON, counted without building the text.
fn json_len(value: &Value) -> u64 {
    let mut counted = Counted::default();
    match serde_json::to_writer(&mut counted, value) {
        Ok(()) => counted.0,
        Err(_) => u64::MAX,
    }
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

fn folder_name(key: &str) -> String {
    format!("architecture/w/{key}")
}

/// The key of a working folder's entry: `<folderKey>-<shape>-<detectors>`. `folderKey` is the
/// first 16 hexadecimal digits of the SHA-256 of the folder's real path; `shape` the first 8 of
/// the SHA-256 of the walk's `limits`, the plan's `budget` and whether a repository gave the
/// ignore rules (`repo`), so a repository's full read, a folder's full read and a quick summary
/// of the same folder keep entries of their own.
pub(crate) fn folder_key(root: &Root, limits: Limits, budget: &Budget, repo: bool) -> String {
    let folder = sha256_hex(root.real.to_string_lossy().as_bytes());
    let shape = format!(
        "{} {} {} {} {} {} {} {} {}",
        limits.max_dirs,
        limits.max_files,
        budget.max_files_listed,
        budget.max_files_read,
        budget.max_manifest_bytes,
        budget.max_source_bytes,
        budget.max_total_bytes,
        budget.source_files,
        repo
    );
    let shape = sha256_hex(shape.as_bytes());
    format!(
        "{}-{}-{DETECTORS_VERSION}",
        folder.get(..16).unwrap_or_default(),
        shape.get(..8).unwrap_or_default()
    )
}

/// The cache over a document store.
pub(crate) struct ModelCache {
    store: Arc<dyn DocumentStorePort>,
    /// Serialises the cache's reads and writes, and holds the keys of the folder entries hit
    /// since `architecture/folders` was last written, the most recent last.
    lock: Mutex<Vec<String>>,
}

impl ModelCache {
    /// A cache in `store`.
    pub(crate) fn new(store: Arc<dyn DocumentStorePort>) -> Self {
        Self {
            store,
            lock: Mutex::new(Vec::new()),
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
    /// refreshed in the LRU order (the index is written only when the entry was not already the
    /// most recently used).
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
        if let Some(pos) = index.models.iter().position(|e| e.key == key)
            && pos + 1 < index.models.len()
        {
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
        let bytes = json_len(&value);
        if bytes > MAX_MODEL_BYTES {
            tracing::debug!(bytes, "architecture: a model too large to cache");
            return Ok(false);
        }
        let key = model_key(repo_key, &cached.oid, cached.detectors);
        let _guard = self.lock.lock().await;
        let name = model_name(&key);
        let (mut index, version) = self.read::<IndexDoc>(INDEX, opts).await?;
        index.models.retain(|e| e.key != key);
        index.models.push(IndexEntry {
            key: key.clone(),
            bytes,
        });
        let mut evicted = Vec::new();
        while index.models.len() > MAX_MODELS
            || index.models.iter().map(|e| e.bytes).sum::<u64>() > MAX_TOTAL_BYTES
        {
            evicted.push(index.models.remove(0));
        }
        // Removed before they leave the index, named in it before it is written (see the
        // module documentation).
        for old in &evicted {
            self.store.remove(&model_name(&old.key), opts).await?;
        }
        self.write_index(&index, version, opts).await?;
        let current = self.store.read(&name, opts).await?.map(|d| d.version);
        self.write(&name, &value, current, opts).await?;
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
        let (mut index, version) = self.read::<IndexDoc>(INDEX, opts).await?;
        index.ages.retain(|e| *e != entry);
        index.ages.push(entry);
        let mut evicted = Vec::new();
        while index.ages.len() > MAX_AGES {
            evicted.push(index.ages.remove(0));
        }
        // Removed before they leave the index, named in it before it is written (see the
        // module documentation).
        for old in &evicted {
            self.store.remove(&ages_name(old), opts).await?;
        }
        self.write_index(&index, version, opts).await?;
        let current = self.store.read(&name, opts).await?.map(|d| d.version);
        self.write(&name, &value, current, opts).await
    }

    /// The model stored for the working folder `key` ([`folder_key`]) and the number of files
    /// its scan kept, when the scan that made it had this `fingerprint` and this detectors
    /// version made it, with the version of the entry's document either way. The fingerprint is
    /// compared before the model is parsed, so a miss parses no model. An entry that does not
    /// parse, or that `architecture/folders` does not list, is not answered. A hit writes
    /// nothing: the entry becomes the newest when the list is written next
    /// ([`put_folder`](Self::put_folder)).
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn folder(
        &self,
        key: &str,
        fingerprint: &str,
        opts: &CallOptions,
    ) -> Result<FolderLookup> {
        let mut touched = self.lock.lock().await;
        let Some(doc) = self.store.read(&folder_name(key), opts).await? else {
            return Ok(FolderLookup::default());
        };
        let miss = FolderLookup {
            hit: None,
            version: Some(doc.version),
        };
        let field = |name: &str| doc.doc.get(name);
        if field("fingerprint").and_then(Value::as_str) != Some(fingerprint)
            || field("detectors").and_then(Value::as_u64) != Some(u64::from(DETECTORS_VERSION))
        {
            return Ok(miss);
        }
        let Ok(entry) = serde_json::from_value::<FolderEntry>(doc.doc) else {
            return Ok(miss);
        };
        if entry.detectors != DETECTORS_VERSION
            || entry.model.detectors != DETECTORS_VERSION
            || entry.fingerprint != fingerprint
        {
            return Ok(miss);
        }
        let (index, _) = self.read::<FoldersDoc>(FOLDERS, opts).await?;
        if !index.entries.iter().any(|e| e.key == key) {
            return Ok(miss);
        }
        touched.retain(|k| k != key);
        touched.push(key.to_owned());
        Ok(FolderLookup {
            hit: Some((entry.files_kept, entry.model)),
            version: miss.version,
        })
    }

    /// Stores `model` as the last model of the working folder `key` ([`folder_key`]), made by a
    /// scan with this `fingerprint` that kept `files_kept` files, over the entry's document at
    /// `version` (as [`folder`](Self::folder) found it; another version written meanwhile is
    /// written over), and evicts the least recently used entries beyond the limits: the entries
    /// hit since the list was last written count as used after every other, in the order they
    /// were hit, and this one last. Answers whether it was stored: an entry above
    /// [`MAX_FOLDER_MODEL_BYTES`] is not. The entries evicted are removed first, then the list
    /// is written, naming this entry, then the entry (see the module documentation).
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn put_folder(
        &self,
        key: &str,
        fingerprint: &str,
        files_kept: u32,
        model: &ArchModel,
        version: Option<u64>,
        opts: &CallOptions,
    ) -> Result<bool> {
        let value = serde_json::to_value(FolderEntryRef {
            detectors: DETECTORS_VERSION,
            fingerprint,
            files_kept,
            model,
        })
        .unwrap_or(Value::Null);
        let bytes = json_len(&value);
        if bytes > MAX_FOLDER_MODEL_BYTES {
            tracing::debug!(bytes, "architecture: a folder's model too large to keep");
            return Ok(false);
        }
        let mut touched = self.lock.lock().await;
        let (mut index, list_version) = self.read::<FoldersDoc>(FOLDERS, opts).await?;
        for hit in touched.drain(..) {
            if let Some(pos) = index.entries.iter().position(|e| e.key == hit) {
                let e = index.entries.remove(pos);
                index.entries.push(e);
            }
        }
        index.entries.retain(|e| e.key != key);
        index.entries.push(IndexEntry {
            key: key.to_owned(),
            bytes,
        });
        let mut evicted = Vec::new();
        while index.entries.len() > MAX_FOLDERS
            || index.entries.iter().map(|e| e.bytes).sum::<u64>() > MAX_FOLDER_BYTES
        {
            evicted.push(index.entries.remove(0));
        }
        for old in &evicted {
            self.store.remove(&folder_name(&old.key), opts).await?;
        }
        let doc = serde_json::to_value(&index).unwrap_or(Value::Null);
        self.write(FOLDERS, &doc, list_version, opts).await?;
        self.write(&folder_name(key), &value, version, opts).await?;
        Ok(true)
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

    /// The keys of the folder entries, the oldest first.
    ///
    /// # Errors
    ///
    /// The store's errors.
    #[cfg(test)]
    pub(crate) async fn folder_keys(&self, opts: &CallOptions) -> Result<Vec<String>> {
        let (index, _) = self.read::<FoldersDoc>(FOLDERS, opts).await?;
        Ok(index.entries.into_iter().map(|e| e.key).collect())
    }

    /// Deletes every document of the cache: models, ages answers, the index, the folder entries
    /// and their list.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub(crate) async fn clear(&self, opts: &CallOptions) -> Result<()> {
        let mut touched = self.lock.lock().await;
        touched.clear();
        let (index, _) = self.read::<IndexDoc>(INDEX, opts).await?;
        for e in &index.models {
            self.store.remove(&model_name(&e.key), opts).await?;
        }
        for e in &index.ages {
            self.store.remove(&ages_name(e), opts).await?;
        }
        self.store.remove(INDEX, opts).await?;
        let (folders, _) = self.read::<FoldersDoc>(FOLDERS, opts).await?;
        for e in &folders.entries {
            self.store.remove(&folder_name(&e.key), opts).await?;
        }
        self.store.remove(FOLDERS, opts).await
    }
}

/// The name of the folder entry of `key` (for tests that plant a document).
#[cfg(test)]
pub(crate) fn folder_document(key: &str) -> String {
    folder_name(key)
}

/// The name of the cached model of `oid` (for tests that plant a document).
#[cfg(test)]
pub(crate) fn model_document(repo_key: &str, oid: &str, detectors: u32) -> String {
    model_name(&model_key(repo_key, oid, detectors))
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
