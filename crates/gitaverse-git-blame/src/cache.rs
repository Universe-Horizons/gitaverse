//! Blame cache keyed by (repository, commit, path, options) and the port that uses it. Port of
//! `blame/cache.ts`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures_lite::StreamExt;
use futures_lite::future::or;
use gitaverse_domain::{RepoRelativePath, RepositoryInfo, Revspec};
use gitaverse_kernel::{AppError, CallOptions, CancellationToken, ResultStream, StreamSummary};
use gitaverse_ports::{BlameHunk, BlameOptions, BlamePort};

use crate::blame_cli::BlameCli;

/// Default capacity of a [`BlameCache`]: 32 MiB of estimated hunk data.
pub const DEFAULT_BLAME_CACHE_BYTES: usize = 32 * 1024 * 1024;

const HUNK_OVERHEAD: usize = 512;
const LINE_OVERHEAD: usize = 16;

/// Two bytes per UTF-16 code unit of `s` (the TypeScript estimate, kept so that capacities mean
/// the same in both implementations).
fn utf16_bytes(s: &str) -> usize {
    2 * s.chars().map(char::len_utf16).sum::<usize>()
}

fn estimate_hunk_bytes(h: &BlameHunk) -> usize {
    let mut n = HUNK_OVERHEAD + utf16_bytes(&h.summary) + utf16_bytes(h.path.as_str());
    for l in &h.lines {
        n += LINE_OVERHEAD + utf16_bytes(l);
    }
    n
}

/// A rough in-memory size of `hunks` (strings as UTF-16 plus per-object overhead, as in
/// TypeScript).
pub fn estimate_hunks_bytes(hunks: &[BlameHunk]) -> usize {
    hunks.iter().map(estimate_hunk_bytes).sum()
}

#[derive(Debug)]
struct Entry {
    hunks: Arc<[BlameHunk]>,
    bytes: usize,
    repo_id: String,
    /// Recency: a larger stamp is more recent.
    stamp: u64,
}

#[derive(Debug, Default)]
struct CacheState {
    entries: HashMap<String, Entry>,
    /// Keys by recency stamp, least recently used first.
    order: BTreeMap<u64, String>,
    next_stamp: u64,
    bytes: usize,
}

impl CacheState {
    fn stamp(&mut self) -> u64 {
        self.next_stamp += 1;
        self.next_stamp
    }

    fn delete(&mut self, key: &str) {
        if let Some(e) = self.entries.remove(key) {
            self.order.remove(&e.stamp);
            self.bytes -= e.bytes;
        }
    }
}

/// A least-recently-used cache of completed blames. Keys name an immutable commit, so entries
/// never go stale; they are only evicted by capacity or [`clear`](Self::clear) /
/// [`invalidate_repo`](Self::invalidate_repo). A result larger than the capacity is not
/// stored. Shared between calls (interior mutability; no lock is held across an await).
#[derive(Debug)]
pub struct BlameCache {
    max: usize,
    state: Mutex<CacheState>,
}

impl Default for BlameCache {
    fn default() -> Self {
        Self::new(DEFAULT_BLAME_CACHE_BYTES)
    }
}

impl BlameCache {
    /// A cache holding up to `max_bytes` of estimated hunk data (`0` stores nothing).
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max: max_bytes,
            state: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, CacheState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The cache key of one blame: repository id and common directory, commit id, flags, path.
    pub fn key(
        repo: &RepositoryInfo,
        oid: &str,
        path: &RepoRelativePath,
        opts: &BlameOptions,
    ) -> String {
        let flags = format!(
            "{}{}{}",
            if opts.ignore_whitespace { "w" } else { "" },
            if opts.moves { "M" } else { "" },
            if opts.copies { "C" } else { "" },
        );
        [
            repo.id.as_str(),
            repo.common_dir.as_str(),
            oid,
            &flags,
            path.as_str(),
        ]
        .join("\0")
    }

    /// The hunks stored under `key`, refreshing their recency.
    pub fn get(&self, key: &str) -> Option<Arc<[BlameHunk]>> {
        let mut s = self.lock();
        let stamp = s.stamp();
        let entry = s.entries.get_mut(key)?;
        let old = std::mem::replace(&mut entry.stamp, stamp);
        let hunks = Arc::clone(&entry.hunks);
        s.order.remove(&old);
        s.order.insert(stamp, key.to_owned());
        Some(hunks)
    }

    /// Stores `hunks` under `key` (replacing an entry with that key) and evicts the least
    /// recently used entries beyond the capacity. Returns false, and drops any entry under
    /// `key`, when `hunks` alone exceed the capacity.
    pub fn set(&self, key: &str, repo_id: &str, hunks: Arc<[BlameHunk]>) -> bool {
        let bytes = estimate_hunks_bytes(&hunks);
        let mut s = self.lock();
        s.delete(key);
        if bytes > self.max {
            return false;
        }
        let stamp = s.stamp();
        s.entries.insert(
            key.to_owned(),
            Entry {
                hunks,
                bytes,
                repo_id: repo_id.to_owned(),
                stamp,
            },
        );
        s.order.insert(stamp, key.to_owned());
        s.bytes += bytes;
        while s.bytes > self.max {
            let Some((_, oldest)) = s.order.pop_first() else {
                break;
            };
            if let Some(e) = s.entries.remove(&oldest) {
                s.bytes -= e.bytes;
            }
        }
        true
    }

    /// Drops every entry of one repository.
    pub fn invalidate_repo(&self, repo_id: &str) {
        let mut s = self.lock();
        let keys: Vec<String> = s
            .entries
            .iter()
            .filter(|(_, e)| e.repo_id == repo_id)
            .map(|(k, _)| k.clone())
            .collect();
        for k in keys {
            s.delete(&k);
        }
    }

    /// Drops every entry.
    pub fn clear(&self) {
        let mut s = self.lock();
        s.entries.clear();
        s.order.clear();
        s.bytes = 0;
    }

    /// The capacity in estimated bytes.
    pub fn max_bytes(&self) -> usize {
        self.max
    }

    /// The number of entries (TS `size`).
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    /// True when nothing is stored.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The estimated bytes stored.
    pub fn bytes(&self) -> usize {
        self.lock().bytes
    }
}

fn summary(count: u64) -> StreamSummary {
    StreamSummary {
        count,
        partial: false,
    }
}

fn reason_of(token: &CancellationToken) -> AppError {
    token.reason().unwrap_or_else(AppError::cancelled)
}

/// Decorator that serves repeated blames from a [`BlameCache`]. The revision is first resolved
/// to a commit id, so a moving ref (`HEAD`, a branch) never returns stale data; only fully
/// successful runs are stored. A hit replays the stored hunks without starting git.
#[derive(Debug, Clone)]
pub struct CachingBlamePort {
    inner: Arc<BlameCli>,
    cache: Arc<BlameCache>,
}

impl CachingBlamePort {
    /// `inner` with results kept in `cache`.
    pub fn new(inner: Arc<BlameCli>, cache: Arc<BlameCache>) -> Self {
        Self { inner, cache }
    }
}

impl BlamePort for CachingBlamePort {
    fn blame(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        path: &RepoRelativePath,
        blame: &BlameOptions,
        opts: &CallOptions,
    ) -> ResultStream<BlameHunk> {
        let inner = Arc::clone(&self.inner);
        let cache = Arc::clone(&self.cache);
        let (repo, rev, path, blame) = (repo.clone(), rev.clone(), path.clone(), *blame);
        let base = opts.clone();
        ResultStream::with_cancel(
            move |push, token| async move {
                let call = CallOptions {
                    cancel: token.clone(),
                    ..base
                };
                let oid = inner.resolve(&repo, &rev, &call).await?;
                let key = BlameCache::key(&repo, oid.as_str(), &path, &blame);
                if let Some(cached) = cache.get(&key) {
                    tracing::debug!(hunks = cached.len(), "blame served from the cache");
                    let mut count: u64 = 0;
                    for h in cached.iter() {
                        if token.is_cancelled() {
                            return Err(reason_of(&token));
                        }
                        push.push(h.clone()).await;
                        count += 1;
                    }
                    return Ok(summary(count));
                }
                let mut source = inner.blame(&repo, &Revspec::from(oid), &path, &blame, &call);
                // Hunks are kept for the cache only while they fit: a blame larger than the
                // cache is streamed through without being buffered.
                let mut all: Option<Vec<BlameHunk>> = Some(Vec::new());
                let mut bytes = 0;
                let mut count: u64 = 0;
                loop {
                    let next = or(async { source.next().await }, async {
                        token.cancelled().await;
                        None
                    })
                    .await;
                    let Some(h) = next else {
                        break;
                    };
                    if let Some(list) = all.as_mut() {
                        bytes += estimate_hunk_bytes(&h);
                        if bytes > cache.max_bytes() {
                            all = None;
                        } else {
                            list.push(h.clone());
                        }
                    }
                    count += 1;
                    push.push(h).await;
                    if token.is_cancelled() {
                        break;
                    }
                }
                if token.is_cancelled() {
                    source.cancel();
                    return Err(reason_of(&token));
                }
                source.completion().await?;
                if let Some(all) = all {
                    cache.set(&key, repo.id.as_str(), all.into());
                }
                Ok(summary(count))
            },
            &opts.cancel,
        )
    }
}
