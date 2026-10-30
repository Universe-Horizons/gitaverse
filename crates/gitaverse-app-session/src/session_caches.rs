//! Per-session caches versioned by area generations (architecture.md §9.3). Port of
//! `session/session-caches.ts`.

use std::collections::HashSet;
use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_domain::{
    Blob, CHANGE_AREAS, ChangeArea, Commit, Diff, FileDiff, Generations, Oid, Ref,
    RepositoryOperationState, UntrackedMode, WorkingTreeStatus,
};
use gitaverse_kernel::{
    ByteBoundedLru, ByteBudgetSlice, Deferred, GenerationVector, Lru, Resolver, Result,
    SingleValueCache, deferred,
};

use crate::generation_clock::GenerationClock;

/// The lazily loaded commit tier next to the columnar graph. Domain has no separate
/// `CommitDetails` record; a fully loaded `Commit` is exactly that.
pub type CommitDetails = Commit;

/// Name of a generation-checked cache of [`SessionCaches`] (TS `SessionCacheName`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionCacheName {
    /// `refs`: the ref listing.
    Refs,
    /// `status`: the working tree status.
    Status,
    /// `opState`: the in-progress operation.
    OpState,
}

/// Areas each single-value cache depends on (TS `sessionCacheAreas`). Status also reports
/// upstream tracking, the stash count and the in-progress operation, so refs, stash and config
/// changes invalidate it too.
pub const fn session_cache_areas(name: SessionCacheName) -> &'static [ChangeArea] {
    match name {
        SessionCacheName::Refs => &[ChangeArea::Refs],
        SessionCacheName::Status => &[
            ChangeArea::Head,
            ChangeArea::Index,
            ChangeArea::Worktree,
            ChangeArea::OpState,
            ChangeArea::Refs,
            ChangeArea::Stash,
            ChangeArea::Config,
        ],
        SessionCacheName::OpState => &[ChangeArea::OpState],
    }
}

/// How many runs of other loads one load waits for before it runs its loader itself.
const MAX_JOINS: u32 = 3;

/// Key prefix of diff and blob entries that depend on the index or the working tree (e.g.
/// `live:worktree:src/a.ts`). Such entries are dropped when `head`, `index` or `worktree`
/// change; every other key must name immutable objects (commit or blob ids) and stays cached.
pub const LIVE_CACHE_KEY_PREFIX: &str = "live:";

const LIVE_AREAS: [ChangeArea; 3] = [ChangeArea::Head, ChangeArea::Index, ChangeArea::Worktree];

/// Options of [`SessionCaches`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionCachesOptions {
    /// Capacity of the commit details LRU (default 512, at least 1).
    pub details_max: Option<usize>,
    /// Estimated bytes the commit details LRU may hold (default
    /// [`DETAILS_MAX_BYTES`], at least 1); a single larger record is not cached.
    pub details_max_bytes: Option<u64>,
}

/// Default byte capacity of the commit details LRU: 512 typical commits take well under it,
/// and a few commits with huge messages cannot pin more.
pub const DETAILS_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// Statistics of [`SessionCaches`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionCachesStats {
    /// Loads answered from the cache.
    pub hits: u64,
    /// Loader runs.
    pub loads: u64,
    /// Loads whose result was discarded because an area changed while they ran.
    pub cas_rejected: u64,
    /// Loads answered by joining a loader run already in flight at the same generations.
    pub joined: u64,
}

/// A cached value and the generations it was read at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCached<T> {
    /// The value.
    pub value: T,
    /// The generations at which it was read.
    pub generations: Generations,
}

fn to_vector(g: &Generations) -> GenerationVector<ChangeArea> {
    CHANGE_AREAS.iter().map(|a| (*a, g.get(*a))).collect()
}

fn from_vector(v: &GenerationVector<ChangeArea>) -> Generations {
    let mut g = Generations::zero();
    for (area, n) in v {
        *g.get_mut(*area) = *n;
    }
    g
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A generation-checked single-value cache (the kernel `SingleValueCache` over the session's
/// change areas, shareable), with the loader run in flight that concurrent loads may join.
pub struct SessionValueCache<T> {
    inner: Mutex<SingleValueCache<T, ChangeArea>>,
    flight: Mutex<FlightSlot<T>>,
}

/// The loader run of [`SessionCaches::load`] in flight for one cache, if any.
struct FlightSlot<T> {
    next: u64,
    current: Option<InFlight<T>>,
}

/// A loader run: its id, the variant it reads (e.g. the untracked-files mode of a status), the
/// generations it started at, and the loads waiting for its value.
struct InFlight<T> {
    id: u64,
    variant: u8,
    seen: Generations,
    waiters: Vec<Resolver<T>>,
}

/// What a load does when the cache missed.
enum Turn<T> {
    /// Wait for the run in flight; `None` when it ended without a value to share.
    Join(Deferred<T>),
    /// Run the loader as run `id`, reading at generations `seen`.
    Lead { id: u64, seen: Generations },
}

/// Ends run `id` of `cache` when dropped: waiters still registered get `None` and load again
/// (the leader failed, was cancelled, or its value raced with a change).
struct LeadGuard<'a, T> {
    cache: &'a SessionValueCache<T>,
    id: u64,
}

impl<T> LeadGuard<'_, T> {
    /// Ends the run, handing `value` to its waiters.
    fn share(self, value: &T)
    where
        T: Clone,
    {
        for waiter in self.cache.end_flight(self.id) {
            waiter.resolve(value.clone());
        }
    }
}

impl<T> Drop for LeadGuard<'_, T> {
    fn drop(&mut self) {
        // Waiters not yet resolved see `None` once their resolver is dropped here.
        drop(self.cache.end_flight(self.id));
    }
}

impl<T> fmt::Debug for SessionValueCache<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionValueCache")
            .field("cached", &lock(&self.inner).get().is_some())
            .field("in_flight", &lock(&self.flight).current.is_some())
            .finish()
    }
}

impl<T> SessionValueCache<T> {
    /// Joins the run in flight when it reads `variant` and none of `areas` changed since it
    /// started; otherwise registers a new run and returns its id. A run it replaces (stale, or
    /// of another variant) keeps running, but its waiters get `None` at once and load again.
    fn join_or_lead(&self, variant: u8, areas: &[ChangeArea], clock: &GenerationClock) -> Turn<T> {
        let seen = clock.current();
        let mut slot = lock(&self.flight);
        if let Some(run) = &mut slot.current
            && run.variant == variant
            && !clock.changed_since(&run.seen, areas)
        {
            let (resolver, waiting) = deferred();
            run.waiters.push(resolver);
            return Turn::Join(waiting);
        }
        slot.next += 1;
        let id = slot.next;
        let stale = slot.current.replace(InFlight {
            id,
            variant,
            seen,
            waiters: Vec::new(),
        });
        drop(slot);
        // The waiters of a superseded run get `None` now and load at the newer generations.
        drop(stale);
        Turn::Lead { id, seen }
    }

    /// Removes run `id` if it is still the current one; returns its waiters.
    fn end_flight(&self, id: u64) -> Vec<Resolver<T>> {
        let mut slot = lock(&self.flight);
        if slot.current.as_ref().is_some_and(|run| run.id == id) {
            slot.current
                .take()
                .map(|run| run.waiters)
                .unwrap_or_default()
        } else {
            Vec::new()
        }
    }
}

impl<T: Clone> SessionValueCache<T> {
    fn new(areas: &[ChangeArea]) -> Self {
        Self {
            inner: Mutex::new(SingleValueCache::with_areas(areas)),
            flight: Mutex::new(FlightSlot {
                next: 0,
                current: None,
            }),
        }
    }

    /// The cached value and the generations it was read at.
    pub fn get(&self) -> Option<SessionCached<T>> {
        lock(&self.inner).get().map(|c| SessionCached {
            value: c.value.clone(),
            generations: from_vector(&c.generations),
        })
    }

    /// Stores `value` read at `seen` when its areas are unchanged in `current`; see
    /// `SingleValueCache::set_if_unchanged`.
    pub fn set_if_unchanged(&self, value: T, seen: &Generations, current: &Generations) -> bool {
        lock(&self.inner).set_if_unchanged(value, to_vector(seen), &to_vector(current))
    }

    /// Drops the cached value.
    pub fn invalidate(&self) {
        lock(&self.inner).invalidate();
    }
}

/// The commit details LRU (bounded by count and by estimated bytes, keyed by immutable commit
/// id), shareable.
pub struct CommitDetailsCache {
    inner: Mutex<DetailsLru>,
}

/// The entries of [`CommitDetailsCache`] with their estimated sizes and the running total.
struct DetailsLru {
    lru: Lru<Oid, (CommitDetails, u64)>,
    max: usize,
    max_bytes: u64,
    bytes: u64,
}

impl DetailsLru {
    fn remove(&mut self, oid: &Oid) -> bool {
        let Some(bytes) = self.lru.peek(oid).map(|(_, b)| *b) else {
            return false;
        };
        self.lru.delete(oid);
        self.bytes -= bytes;
        true
    }

    fn set(&mut self, oid: Oid, details: CommitDetails) {
        self.remove(&oid);
        let bytes = details_bytes(&details);
        if bytes > self.max_bytes {
            return;
        }
        self.bytes += bytes;
        self.lru.set(oid, (details, bytes));
        while self.lru.len() > self.max || self.bytes > self.max_bytes {
            let Some(oldest) = self.lru.keys().next().cloned() else {
                break;
            };
            self.remove(&oldest);
        }
    }
}

impl fmt::Debug for CommitDetailsCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommitDetailsCache")
            .field("len", &self.len())
            .field("bytes", &self.bytes())
            .finish()
    }
}

impl CommitDetailsCache {
    #[expect(clippy::expect_used, reason = "the LRU's own bound is never 0")]
    fn new(max: usize, max_bytes: u64) -> Self {
        Self {
            inner: Mutex::new(DetailsLru {
                // Eviction is done here, by count and bytes together.
                lru: Lru::new(usize::MAX).expect("invariant: an LRU of at least 1"),
                max: max.max(1),
                max_bytes: max_bytes.max(1),
                bytes: 0,
            }),
        }
    }

    /// The details of `oid`, marking them most recently used.
    pub fn get(&self, oid: &Oid) -> Option<CommitDetails> {
        lock(&self.inner).lru.get(oid).map(|(d, _)| d.clone())
    }

    /// Whether `oid` is cached (recency unchanged).
    pub fn has(&self, oid: &Oid) -> bool {
        lock(&self.inner).lru.has(oid)
    }

    /// Stores `details`, evicting least recently used entries beyond the count or the byte
    /// capacity; details larger than the byte capacity on their own are not stored.
    pub fn set(&self, oid: Oid, details: CommitDetails) {
        lock(&self.inner).set(oid, details);
    }

    /// Removes `oid`; returns whether it was cached.
    pub fn delete(&self, oid: &Oid) -> bool {
        lock(&self.inner).remove(oid)
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        lock(&self.inner).lru.len()
    }

    /// Whether the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Estimated bytes held.
    pub fn bytes(&self) -> u64 {
        lock(&self.inner).bytes
    }

    /// Removes every entry.
    pub fn clear(&self) {
        let mut inner = lock(&self.inner);
        inner.lru.clear();
        inner.bytes = 0;
    }
}

/// A diff cache value (TS `Diff | FileDiff`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffValue {
    /// A diff summary.
    Diff(Diff),
    /// One file's diff.
    File(FileDiff),
}

/// A byte-bounded LRU that remembers which of its keys are `live:` so they can be dropped by
/// area without scanning (TS private class `LiveKeyLru`, exposed as `ByteBoundedLru`).
pub struct LiveKeyLru<V> {
    lru: ByteBoundedLru<String, V>,
    live: Arc<Mutex<HashSet<String>>>,
}

impl<V> fmt::Debug for LiveKeyLru<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveKeyLru")
            .field("live", &lock(&self.live).len())
            .finish_non_exhaustive()
    }
}

impl<V: Clone + Send + 'static> LiveKeyLru<V> {
    fn new(slice: &ByteBudgetSlice, size_of: fn(&V) -> u64) -> Self {
        let live: Arc<Mutex<HashSet<String>>> = Arc::default();
        let evicted = Arc::clone(&live);
        let lru = ByteBoundedLru::with_on_evict(slice, size_of, move |key: &String, _: &V| {
            lock(&evicted).remove(key);
        });
        Self { lru, live }
    }

    /// The value of `key`, marking it most recently used.
    pub fn get(&self, key: &str) -> Option<V> {
        self.lru.get(&key.to_owned())
    }

    /// The value of `key` without changing recency.
    pub fn peek(&self, key: &str) -> Option<V> {
        self.lru.peek(&key.to_owned())
    }

    /// Whether `key` is present.
    pub fn has(&self, key: &str) -> bool {
        self.lru.has(&key.to_owned())
    }

    /// Stores `value` (see `ByteBoundedLru::set`); returns `false` when it does not fit.
    pub fn set(&self, key: &str, value: V) -> bool {
        let stored = self.lru.set(key.to_owned(), value);
        if stored && key.starts_with(LIVE_CACHE_KEY_PREFIX) {
            lock(&self.live).insert(key.to_owned());
        }
        stored
    }

    /// Removes `key`; returns whether it was present.
    pub fn delete(&self, key: &str) -> bool {
        lock(&self.live).remove(key);
        self.lru.delete(&key.to_owned())
    }

    /// Removes every entry.
    pub fn clear(&self) {
        lock(&self.live).clear();
        self.lru.clear();
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.lru.len()
    }

    /// Whether the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.lru.is_empty()
    }

    /// Bytes held.
    pub fn bytes(&self) -> u64 {
        self.lru.bytes()
    }

    /// Removes every `live:` entry.
    pub fn drop_live(&self) {
        let keys: Vec<String> = lock(&self.live).iter().cloned().collect();
        for key in keys {
            self.delete(&key);
        }
    }

    fn dispose(&self) {
        lock(&self.live).clear();
        self.lru.dispose();
    }
}

/// Caches of one session. Single-value caches are compare-and-set by area generation
/// ([`load_refs`](Self::load_refs), [`load_status`](Self::load_status),
/// [`load_op_state`](Self::load_op_state), TS `load(name, loader)`); `diffs` and `blobs` share
/// the session's slice of the global byte budget (`ResourceGovernor`); `details` is
/// bounded by count and bytes and keyed by immutable commit id.
pub struct SessionCaches {
    /// The ref listing (areas `refs`).
    pub refs: SessionValueCache<Vec<Ref>>,
    /// The working tree status (see [`session_cache_areas`]).
    pub status: SessionValueCache<WorkingTreeStatus>,
    /// The in-progress operation (areas `opState`).
    pub op_state: SessionValueCache<RepositoryOperationState>,
    /// Commit details by id.
    pub details: CommitDetailsCache,
    /// Diffs and file diffs (keys naming immutable objects, or `live:` keys).
    pub diffs: LiveKeyLru<DiffValue>,
    /// Blobs (keys naming immutable objects, or `live:` keys).
    pub blobs: LiveKeyLru<Blob>,
    generations: Arc<GenerationClock>,
    stats: Mutex<SessionCachesStats>,
}

impl fmt::Debug for SessionCaches {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionCaches")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl SessionCaches {
    /// Caches of a session whose generations are `generations`; diffs and blobs live in `slice`.
    pub fn new(
        generations: Arc<GenerationClock>,
        slice: &ByteBudgetSlice,
        opts: SessionCachesOptions,
    ) -> Self {
        Self {
            refs: SessionValueCache::new(session_cache_areas(SessionCacheName::Refs)),
            status: SessionValueCache::new(session_cache_areas(SessionCacheName::Status)),
            op_state: SessionValueCache::new(session_cache_areas(SessionCacheName::OpState)),
            details: CommitDetailsCache::new(
                opts.details_max.unwrap_or(512),
                opts.details_max_bytes.unwrap_or(DETAILS_MAX_BYTES),
            ),
            diffs: LiveKeyLru::new(slice, diff_bytes),
            blobs: LiveKeyLru::new(slice, blob_bytes),
            generations,
            stats: Mutex::default(),
        }
    }

    /// Hit, load and compare-and-set counters.
    pub fn stats(&self) -> SessionCachesStats {
        *lock(&self.stats)
    }

    /// `load` of the ref listing.
    ///
    /// # Errors
    ///
    /// The loader's error unchanged (nothing is cached).
    pub async fn load_refs<F, Fut>(&self, loader: F) -> Result<Vec<Ref>>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<Vec<Ref>>>,
    {
        self.load(&self.refs, SessionCacheName::Refs, 0, loader)
            .await
    }

    /// `load` of the working tree status read in untracked-files `mode` (`loader` must read
    /// in that mode): a concurrent load joins only a run of the same mode.
    ///
    /// # Errors
    ///
    /// The loader's error unchanged (nothing is cached).
    pub async fn load_status<F, Fut>(
        &self,
        mode: UntrackedMode,
        loader: F,
    ) -> Result<WorkingTreeStatus>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<WorkingTreeStatus>>,
    {
        let variant = match mode {
            UntrackedMode::All => 0,
            UntrackedMode::Normal => 1,
            UntrackedMode::No => 2,
        };
        self.load(&self.status, SessionCacheName::Status, variant, loader)
            .await
    }

    /// `load` of the in-progress operation.
    ///
    /// # Errors
    ///
    /// The loader's error unchanged (nothing is cached).
    pub async fn load_op_state<F, Fut>(&self, loader: F) -> Result<RepositoryOperationState>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<RepositoryOperationState>>,
    {
        self.load(&self.op_state, SessionCacheName::OpState, 0, loader)
            .await
    }

    /// Returns the cached value when none of its areas changed since it was stored; otherwise
    /// runs `loader` and stores its value only if those areas are still unchanged afterwards. A
    /// read that raced with a change is discarded and retried once; the retry's value is
    /// returned even when it raced again (it is then not stored).
    ///
    /// Single-flight: a load that misses while another load of the same cache and `variant` is
    /// running at unchanged generations waits for that run's stored value instead of starting
    /// its own. When that run fails, is cancelled or races with a change, the waiters load
    /// again themselves (a failure or cancellation is the leader's, not theirs).
    async fn load<T, F, Fut>(
        &self,
        cache: &SessionValueCache<T>,
        name: SessionCacheName,
        variant: u8,
        mut loader: F,
    ) -> Result<T>
    where
        T: Clone,
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let areas = session_cache_areas(name);
        let mut attempt = 0;
        let mut joins = 0;
        loop {
            if let Some(hit) = cache.get()
                && !self.generations.changed_since(&hit.generations, areas)
            {
                lock(&self.stats).hits += 1;
                return Ok(hit.value);
            }
            // A load whose joined runs keep ending without a value loads on its own (run id 0
            // is never registered, so others neither join it nor lose their run to it).
            let turn = if joins < MAX_JOINS {
                cache.join_or_lead(variant, areas, &self.generations)
            } else {
                Turn::Lead {
                    id: 0,
                    seen: self.generations.current(),
                }
            };
            let (id, seen) = match turn {
                Turn::Join(waiting) => {
                    joins += 1;
                    if let Some(value) = waiting.await {
                        lock(&self.stats).joined += 1;
                        return Ok(value);
                    }
                    continue;
                }
                Turn::Lead { id, seen } => (id, seen),
            };
            let guard = LeadGuard { cache, id };
            lock(&self.stats).loads += 1;
            let value = loader().await?;
            if cache.set_if_unchanged(value.clone(), &seen, &self.generations.current()) {
                guard.share(&value);
                return Ok(value);
            }
            drop(guard);
            lock(&self.stats).cas_rejected += 1;
            if attempt >= 1 {
                return Ok(value);
            }
            attempt += 1;
        }
    }

    /// Drops what depends on `areas`; immutable entries (by object id) are kept.
    pub fn invalidate(&self, areas: &[ChangeArea]) {
        if areas.is_empty() {
            return;
        }
        let hits = |name| session_cache_areas(name).iter().any(|a| areas.contains(a));
        if hits(SessionCacheName::Refs) {
            self.refs.invalidate();
        }
        if hits(SessionCacheName::Status) {
            self.status.invalidate();
        }
        if hits(SessionCacheName::OpState) {
            self.op_state.invalidate();
        }
        if areas.iter().any(|a| LIVE_AREAS.contains(a)) {
            self.diffs.drop_live();
            self.blobs.drop_live();
        }
    }

    /// Empties every cache and detaches the byte-bounded ones from their slice. Idempotent.
    pub fn dispose(&self) {
        self.refs.invalidate();
        self.status.invalidate();
        self.op_state.invalidate();
        self.details.clear();
        self.diffs.dispose();
        self.blobs.dispose();
    }
}

/// UTF-16 length of `s`, as JavaScript's `length`.
fn js_len(s: &str) -> u64 {
    u64::try_from(s.encode_utf16().count()).unwrap_or(u64::MAX)
}

/// Approximate retained size of a diff or file diff (UTF-16 text plus per-record overhead).
pub(crate) fn diff_bytes(value: &DiffValue) -> u64 {
    match value {
        DiffValue::Diff(diff) => {
            let mut bytes = 64;
            for file in &diff.files {
                bytes += 160
                    + (js_len(file.path.as_str())
                        + file.orig_path.as_ref().map_or(0, |p| js_len(p.as_str())))
                        * 2;
            }
            bytes
        }
        DiffValue::File(file) => {
            let summary = &file.summary;
            let mut bytes = 256
                + (js_len(summary.path.as_str())
                    + summary.orig_path.as_ref().map_or(0, |p| js_len(p.as_str())))
                    * 2;
            for hunk in &file.hunks {
                bytes += 64 + hunk.header.section.as_deref().map_or(0, js_len) * 2;
                for line in &hunk.lines {
                    bytes += 48 + js_len(&line.text) * 2;
                }
            }
            bytes
        }
    }
}

/// Approximate retained size of commit details (their text plus the record).
pub(crate) fn details_bytes(value: &CommitDetails) -> u64 {
    let sig = |s: &gitaverse_domain::Signature| s.name.len() + s.email.len();
    let mut bytes = 256
        + 48 * value.parents.len()
        + sig(&value.author)
        + sig(&value.committer)
        + value.subject.len()
        + value.body.len();
    if let Some(status) = &value.signature {
        bytes += status.signer.as_ref().map_or(0, String::len)
            + status.key.as_ref().map_or(0, String::len);
    }
    for t in value.trailers.iter().flatten() {
        bytes += 48 + t.token.len() + t.value.len();
    }
    u64::try_from(bytes).unwrap_or(u64::MAX)
}

/// Approximate retained size of a blob (its bytes plus the record).
pub(crate) fn blob_bytes(value: &Blob) -> u64 {
    256 + u64::try_from(value.bytes.len()).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "session_caches_tests.rs"]
mod tests;
