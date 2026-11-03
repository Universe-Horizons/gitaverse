//! The results cache: documents under `analysis/` of the document store (written `0600` by the
//! file store), bounded to 32 MiB, 2 MiB per entry and 200 entries, evicted least recently used
//! first through `DocumentStorePort::remove`.
//!
//! - `analysis/index`: the entries with their sizes in LRU order, and the repositories that have
//!   pointers or marks (so `clear` finds every document; the store cannot list).
//! - `analysis/e/<key>`: one result.
//! - `analysis/latest/<repoKey>`: commit oid → result key (at most 500 per repository), so a
//!   commit's cached result is found without any git work.
//! - `analysis/latest-wip/<repoKey>/<area>`: working-copy probe → result key.
//! - `analysis/marks/<repoKey>`: the reviewer's marks, per result key and claim id.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_lock::Mutex;
use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::{ClockPort, DocumentStorePort};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{AnalysisResult, Mark};

/// Total bytes kept.
pub const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
/// Largest entry kept.
pub const MAX_ENTRY_BYTES: u64 = 2 * 1024 * 1024;
/// Entries kept.
pub const MAX_ENTRIES: usize = 200;
/// Commit pointers kept per repository.
pub const MAX_COMMIT_POINTERS: usize = 500;
/// Working-copy pointers kept per repository and area.
const MAX_WIP_POINTERS: usize = 16;

const INDEX: &str = "analysis/index";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexDoc {
    /// Least recently used first.
    entries: Vec<IndexEntry>,
    /// Repositories with pointers or marks.
    repos: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexEntry {
    key: String,
    bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pointers {
    /// Least recently used first: (probe or oid, result key).
    items: Vec<(String, String)>,
}

/// The cache over a document store.
pub struct Cache {
    store: Arc<dyn DocumentStorePort>,
    lock: Mutex<()>,
    clock: Arc<dyn ClockPort>,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cache")
    }
}

fn entry_name(key: &str) -> String {
    format!("analysis/e/{key}")
}

fn commit_pointers(repo_key: &str) -> String {
    format!("analysis/latest/{repo_key}")
}

fn wip_pointers(repo_key: &str, area: &str) -> String {
    format!("analysis/latest-wip/{repo_key}/{area}")
}

fn marks_name(repo_key: &str) -> String {
    format!("analysis/marks/{repo_key}")
}

/// The working-copy areas a pointer can name.
pub const AREAS: [&str; 2] = ["staged", "unstaged"];

impl Cache {
    /// A cache in `store`.
    pub fn new(store: Arc<dyn DocumentStorePort>, clock: Arc<dyn ClockPort>) -> Self {
        Self {
            store,
            lock: Mutex::new(()),
            clock,
        }
    }

    /// Milliseconds since the epoch.
    pub fn now_ms(&self) -> u64 {
        u64::try_from(self.clock.now().as_millis()).unwrap_or(u64::MAX)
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

    async fn write<T: Serialize>(
        &self,
        name: &str,
        value: &T,
        version: Option<u64>,
        opts: &CallOptions,
    ) -> Result<()> {
        let doc = serde_json::to_value(value).unwrap_or(Value::Null);
        match self.store.write(name, &doc, version, opts).await {
            Ok(_) => Ok(()),
            // Another writer won: reread and write over its version (last writer wins; the
            // cache is best effort and every lookup tolerates a missing entry).
            Err(e) if e.code() == gitaverse_kernel::ErrorCode::Stale => {
                let current = self.store.read(name, opts).await?.map(|d| d.version);
                self.store
                    .write(name, &doc, current, opts)
                    .await
                    .map(|_| ())
            }
            Err(e) => Err(e),
        }
    }

    /// The result stored under `key`, refreshed in the LRU order.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn get(&self, key: &str, opts: &CallOptions) -> Result<Option<AnalysisResult>> {
        let _guard = self.lock.lock().await;
        let Some(doc) = self.store.read(&entry_name(key), opts).await? else {
            return Ok(None);
        };
        let Ok(result) = serde_json::from_value::<AnalysisResult>(doc.doc) else {
            return Ok(None);
        };
        let (mut index, version) = self.read::<IndexDoc>(INDEX, opts).await?;
        if let Some(pos) = index.entries.iter().position(|e| e.key == key) {
            let e = index.entries.remove(pos);
            index.entries.push(e);
            self.write(INDEX, &index, version, opts).await?;
        }
        Ok(Some(result))
    }

    /// Stores `result` under its key, evicting the least recently used entries beyond the
    /// limits. An entry above 2 MiB is not stored.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn put(&self, result: &AnalysisResult, opts: &CallOptions) -> Result<bool> {
        let value = serde_json::to_value(result).unwrap_or(Value::Null);
        let bytes = u64::try_from(value.to_string().len()).unwrap_or(u64::MAX);
        if bytes > MAX_ENTRY_BYTES {
            tracing::info!(bytes, "analysis result too large to cache");
            return Ok(false);
        }
        let _guard = self.lock.lock().await;
        let name = entry_name(&result.result_key);
        let current = self.store.read(&name, opts).await?.map(|d| d.version);
        self.store.write(&name, &value, current, opts).await?;
        let (mut index, version) = self.read::<IndexDoc>(INDEX, opts).await?;
        index.entries.retain(|e| e.key != result.result_key);
        index.entries.push(IndexEntry {
            key: result.result_key.clone(),
            bytes,
        });
        while index.entries.len() > MAX_ENTRIES
            || index.entries.iter().map(|e| e.bytes).sum::<u64>() > MAX_TOTAL_BYTES
        {
            let old = index.entries.remove(0);
            self.store.remove(&entry_name(&old.key), opts).await?;
        }
        self.write(INDEX, &index, version, opts).await?;
        Ok(true)
    }

    async fn note_repo(&self, repo_key: &str, opts: &CallOptions) -> Result<()> {
        let (mut index, version) = self.read::<IndexDoc>(INDEX, opts).await?;
        if !index.repos.iter().any(|r| r == repo_key) {
            index.repos.push(repo_key.to_owned());
            self.write(INDEX, &index, version, opts).await?;
        }
        Ok(())
    }

    async fn point(
        &self,
        name: &str,
        repo_key: &str,
        probe: &str,
        key: &str,
        max: usize,
        opts: &CallOptions,
    ) -> Result<()> {
        let _guard = self.lock.lock().await;
        let (mut ptrs, version) = self.read::<Pointers>(name, opts).await?;
        ptrs.items.retain(|(p, _)| p != probe);
        ptrs.items.push((probe.to_owned(), key.to_owned()));
        if ptrs.items.len() > max {
            let extra = ptrs.items.len() - max;
            ptrs.items.drain(..extra);
        }
        self.write(name, &ptrs, version, opts).await?;
        self.note_repo(repo_key, opts).await
    }

    async fn lookup(&self, name: &str, probe: &str, opts: &CallOptions) -> Result<Option<String>> {
        let (ptrs, _) = self.read::<Pointers>(name, opts).await?;
        Ok(ptrs
            .items
            .into_iter()
            .rev()
            .find(|(p, _)| p == probe)
            .map(|(_, k)| k))
    }

    /// Remembers that `oid` of `repo_key` was analysed into `key`.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn point_commit(
        &self,
        repo_key: &str,
        oid: &str,
        key: &str,
        opts: &CallOptions,
    ) -> Result<()> {
        self.point(
            &commit_pointers(repo_key),
            repo_key,
            oid,
            key,
            MAX_COMMIT_POINTERS,
            opts,
        )
        .await
    }

    /// The result key of `oid`, from one pointer document.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn commit_key(
        &self,
        repo_key: &str,
        oid: &str,
        opts: &CallOptions,
    ) -> Result<Option<String>> {
        self.lookup(&commit_pointers(repo_key), oid, opts).await
    }

    /// Remembers the working-copy `probe` of `area` analysed into `key`.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn point_wip(
        &self,
        repo_key: &str,
        area: &str,
        probe: &str,
        key: &str,
        opts: &CallOptions,
    ) -> Result<()> {
        self.point(
            &wip_pointers(repo_key, area),
            repo_key,
            probe,
            key,
            MAX_WIP_POINTERS,
            opts,
        )
        .await
    }

    /// The result key of a working-copy probe.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn wip_key(
        &self,
        repo_key: &str,
        area: &str,
        probe: &str,
        opts: &CallOptions,
    ) -> Result<Option<String>> {
        self.lookup(&wip_pointers(repo_key, area), probe, opts)
            .await
    }

    /// Sets (or with [`Mark::None`] clears) a mark.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn set_mark(
        &self,
        repo_key: &str,
        result_key: &str,
        claim_id: &str,
        mark: Mark,
        opts: &CallOptions,
    ) -> Result<()> {
        let _guard = self.lock.lock().await;
        let name = marks_name(repo_key);
        let (mut marks, version) = self
            .read::<BTreeMap<String, BTreeMap<String, Mark>>>(&name, opts)
            .await?;
        let per = marks.entry(result_key.to_owned()).or_default();
        if mark == Mark::None {
            per.remove(claim_id);
        } else {
            per.insert(claim_id.to_owned(), mark);
        }
        marks.retain(|_, m| !m.is_empty());
        self.write(&name, &marks, version, opts).await?;
        self.note_repo(repo_key, opts).await
    }

    /// The marks of one result.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn marks(
        &self,
        repo_key: &str,
        result_key: &str,
        opts: &CallOptions,
    ) -> Result<BTreeMap<String, Mark>> {
        let (mut marks, _) = self
            .read::<BTreeMap<String, BTreeMap<String, Mark>>>(&marks_name(repo_key), opts)
            .await?;
        Ok(marks.remove(result_key).unwrap_or_default())
    }

    /// How many results are cached.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn count(&self, opts: &CallOptions) -> Result<usize> {
        Ok(self.read::<IndexDoc>(INDEX, opts).await?.0.entries.len())
    }

    /// Deletes every document of the cache: entries, pointers, marks and the index.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn clear(&self, opts: &CallOptions) -> Result<()> {
        let _guard = self.lock.lock().await;
        let (index, _) = self.read::<IndexDoc>(INDEX, opts).await?;
        for e in &index.entries {
            self.store.remove(&entry_name(&e.key), opts).await?;
        }
        for r in &index.repos {
            self.store.remove(&commit_pointers(r), opts).await?;
            for area in AREAS {
                self.store.remove(&wip_pointers(r, area), opts).await?;
            }
            self.store.remove(&marks_name(r), opts).await?;
        }
        self.store.remove(INDEX, opts).await
    }
}

#[cfg(test)]
mod tests {
    use futures_lite::future::block_on;
    use gitaverse_ports::{Effort, ModelUsage};
    use gitaverse_testing::{FakeClock, InMemoryDocumentStore};

    use super::*;
    use crate::model::{
        AiRisk, AnalysisBackend, Cuts, Dropped, Impact, Ledger, Signals, Tour, Verdict,
    };

    fn result(key: &str, padding: usize) -> AnalysisResult {
        AnalysisResult {
            result_key: key.to_owned(),
            requested_model: "m".into(),
            served_model: "m".into(),
            fallback_used: false,
            effort: Effort::Medium,
            verdict: Verdict {
                summary: "x".repeat(padding),
                ai_risk: AiRisk::Low,
                evidence: Vec::new(),
                signals: Signals::default(),
            },
            impact: Impact::default(),
            ledger: Ledger::default(),
            tour: Tour::default(),
            dropped: Dropped::default(),
            truncated_text: 0,
            usage: ModelUsage::default(),
            exact_input_tokens: None,
            cost_usd: None,
            backend: AnalysisBackend::ClaudeCode,
            cost_reported: false,
            created_at_ms: 0,
            cuts: Cuts::default(),
            catalogue: Vec::new(),
        }
    }

    fn cache() -> (Cache, Arc<InMemoryDocumentStore>) {
        let store = Arc::new(InMemoryDocumentStore::new());
        (
            Cache::new(
                Arc::clone(&store) as Arc<dyn DocumentStorePort>,
                Arc::new(FakeClock::new()),
            ),
            store,
        )
    }

    fn o() -> CallOptions {
        CallOptions::default()
    }

    #[test]
    fn keeps_at_most_two_hundred_entries_evicting_the_least_recently_used() {
        let (c, store) = cache();
        for i in 0..MAX_ENTRIES {
            assert!(block_on(c.put(&result(&format!("k{i}"), 10), &o())).unwrap());
        }
        // Reading k0 makes k1 the least recently used.
        assert!(block_on(c.get("k0", &o())).unwrap().is_some());
        block_on(c.put(&result("new", 10), &o())).unwrap();
        assert_eq!(block_on(c.count(&o())).unwrap(), MAX_ENTRIES);
        assert!(block_on(c.get("k0", &o())).unwrap().is_some());
        assert!(block_on(c.get("k1", &o())).unwrap().is_none());
        assert!(!store.names().contains(&"analysis/e/k1".to_owned()));
    }

    #[test]
    fn keeps_at_most_thirty_two_mebibytes_and_refuses_an_entry_over_two() {
        let (c, store) = cache();
        let big = 1_900_000;
        for i in 0..18 {
            block_on(c.put(&result(&format!("b{i}"), big), &o())).unwrap();
        }
        let n = block_on(c.count(&o())).unwrap();
        assert!(
            n < 18 && n * big <= usize::try_from(MAX_TOTAL_BYTES).unwrap(),
            "{n}"
        );
        assert!(block_on(c.get("b0", &o())).unwrap().is_none());
        assert!(block_on(c.get("b17", &o())).unwrap().is_some());
        assert!(!block_on(c.put(&result("huge", 2_200_000), &o())).unwrap());
        assert!(!store.names().contains(&"analysis/e/huge".to_owned()));
    }

    #[test]
    fn pointers_and_marks_are_found_again_and_cleared_with_everything() {
        let (c, store) = cache();
        block_on(c.put(&result("r1", 1), &o())).unwrap();
        block_on(c.point_commit("repo", "oid1", "r1", &o())).unwrap();
        block_on(c.point_wip("repo", "staged", "probe", "r1", &o())).unwrap();
        block_on(c.set_mark("repo", "r1", "claim", Mark::OpenIssue, &o())).unwrap();
        assert_eq!(
            block_on(c.commit_key("repo", "oid1", &o()))
                .unwrap()
                .as_deref(),
            Some("r1")
        );
        assert_eq!(
            block_on(c.wip_key("repo", "staged", "probe", &o()))
                .unwrap()
                .as_deref(),
            Some("r1")
        );
        assert_eq!(
            block_on(c.marks("repo", "r1", &o())).unwrap().get("claim"),
            Some(&Mark::OpenIssue)
        );
        block_on(c.set_mark("repo", "r1", "claim", Mark::None, &o())).unwrap();
        assert_eq!(block_on(c.marks("repo", "r1", &o())).unwrap().len(), 0);
        block_on(c.clear(&o())).unwrap();
        assert_eq!(store.names(), Vec::<String>::new());
    }
}
