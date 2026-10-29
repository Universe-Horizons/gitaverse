//! A global byte budget shared by weight ([`ByteBudget`]), its per-owner slices
//! ([`ByteBudgetSlice`]) and the byte-bounded LRU caches that live in a slice
//! ([`ByteBoundedLru`]) (architecture.md §9.3, §9.7). Port of
//! `packages/kernel/src/byte-budget.ts`.
//!
//! All types are thread-safe handles. No lock is held while a consumer is asked to evict or an
//! eviction callback runs, so callbacks may read the budget and its slices.

use std::collections::HashMap;
use std::fmt;
use std::hash::Hash;
use std::sync::{Arc, Mutex, Weak};

use crate::linked_map::LinkedMap;
use crate::release::Release;
use crate::wake::lock;

/// Something holding bytes in a slice that can give them back on demand (a cache).
pub trait ByteConsumer: Send + Sync {
    /// Bytes currently held.
    fn bytes(&self) -> u64;

    /// Evicts entries, least valuable first, until at least one byte has been returned to the
    /// slice through [`ByteBudgetSlice::free`]. A consumer whose `bytes` is positive must
    /// therefore free something: zero-sized entries alone never satisfy a call. Returns `false`
    /// when nothing could be freed.
    fn evict(&self) -> bool;
}

/// Identifies an attached consumer, for [`ByteBudgetSlice::acquire`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConsumerId(u64);

/// The registration of a consumer in a slice (see [`ByteBudgetSlice::attach`]). Dropping it
/// detaches the consumer: it is never asked to evict again.
#[must_use = "dropping an Attachment detaches the consumer"]
#[derive(Debug)]
pub struct Attachment {
    id: ConsumerId,
    _release: Release,
}

impl Attachment {
    /// The consumer's id, to pass as the requester of [`ByteBudgetSlice::acquire`].
    pub fn id(&self) -> ConsumerId {
        self.id
    }
}

struct SliceState {
    owner: String,
    weight: u32,
    limit: u64,
    used: u64,
    released: bool,
    consumers: Vec<(ConsumerId, Weak<dyn ByteConsumer>)>,
}

struct BudgetState {
    total: u64,
    /// Unreleased slices, in reservation order.
    live: Vec<(u64, Weak<SliceHandle>)>,
    /// Every slice that still has a handle (released ones included).
    slices: HashMap<u64, SliceState>,
    next_id: u64,
}

struct Shared {
    state: Mutex<BudgetState>,
}

/// A fixed number of bytes shared among owners by weight. A process normally has one, held by
/// the `ResourceGovernor`, with one slice per session weighted by recency and visibility.
///
/// Clones are handles to the same budget.
#[derive(Clone)]
pub struct ByteBudget {
    shared: Arc<Shared>,
}

impl ByteBudget {
    /// A budget of `total_bytes`.
    pub fn new(total_bytes: u64) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(BudgetState {
                    total: total_bytes,
                    live: Vec::new(),
                    slices: HashMap::new(),
                    next_id: 0,
                }),
            }),
        }
    }

    /// Total bytes shared by all slices.
    pub fn total_bytes(&self) -> u64 {
        lock(&self.shared.state).total
    }

    /// Bytes in use across all live slices.
    pub fn used(&self) -> u64 {
        let state = lock(&self.shared.state);
        state
            .live
            .iter()
            .filter_map(|(id, _)| state.slices.get(id))
            .map(|s| s.used)
            .sum()
    }

    /// Live (unreleased) slices, in reservation order.
    pub fn slices(&self) -> Vec<ByteBudgetSlice> {
        lock(&self.shared.state)
            .live
            .iter()
            .filter_map(|(_, handle)| handle.upgrade())
            .map(|handle| ByteBudgetSlice { handle })
            .collect()
    }

    /// Changes the total; every slice is re-sized (shrinking slices evict).
    pub fn resize(&self, total_bytes: u64) {
        lock(&self.shared.state).total = total_bytes;
        redistribute(&self.shared);
    }

    /// Creates a slice for `owner` with relative `weight` and re-sizes all slices. Owners are
    /// labels for diagnostics; they need not be unique. The slice is released when its last
    /// handle is dropped.
    pub fn reserve(&self, owner: impl Into<String>, weight: u32) -> ByteBudgetSlice {
        let handle = {
            let mut state = lock(&self.shared.state);
            let id = state.next_id;
            state.next_id += 1;
            state.slices.insert(
                id,
                SliceState {
                    owner: owner.into(),
                    weight,
                    limit: 0,
                    used: 0,
                    released: false,
                    consumers: Vec::new(),
                },
            );
            let handle = Arc::new(SliceHandle {
                shared: Arc::clone(&self.shared),
                id,
            });
            state.live.push((id, Arc::downgrade(&handle)));
            handle
        };
        redistribute(&self.shared);
        ByteBudgetSlice { handle }
    }
}

impl fmt::Debug for ByteBudget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ByteBudget")
            .field("total_bytes", &self.total_bytes())
            .field("used", &self.used())
            .finish()
    }
}

struct SliceHandle {
    shared: Arc<Shared>,
    id: u64,
}

impl Drop for SliceHandle {
    fn drop(&mut self) {
        release_slice(&self.shared, self.id);
        lock(&self.shared.state).slices.remove(&self.id);
    }
}

/// One owner's share of a [`ByteBudget`]. `limit` is recomputed whenever any slice of the
/// budget is reserved, released or re-weighted, and the slice evicts from its consumers
/// whenever `used` would exceed `limit`. Invariant after every public call: `used <= limit`.
///
/// Clones are handles to the same slice; dropping the last one releases it.
#[derive(Clone)]
pub struct ByteBudgetSlice {
    handle: Arc<SliceHandle>,
}

impl PartialEq for ByteBudgetSlice {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.handle, &other.handle)
    }
}

impl Eq for ByteBudgetSlice {}

impl ByteBudgetSlice {
    fn read<R>(&self, f: impl FnOnce(&SliceState) -> R) -> Option<R> {
        lock(&self.handle.shared.state)
            .slices
            .get(&self.handle.id)
            .map(f)
    }

    /// The owner label.
    pub fn owner(&self) -> String {
        self.read(|s| s.owner.clone()).unwrap_or_default()
    }

    /// The weight (0 once released).
    pub fn weight(&self) -> u32 {
        self.read(|s| if s.released { 0 } else { s.weight })
            .unwrap_or(0)
    }

    /// Bytes currently allotted: ⌊total × weight / Σ weights⌋.
    pub fn limit(&self) -> u64 {
        self.read(|s| s.limit).unwrap_or(0)
    }

    /// Bytes currently held by the slice's consumers.
    pub fn used(&self) -> u64 {
        self.read(|s| s.used).unwrap_or(0)
    }

    /// Whether the slice has been released.
    pub fn is_released(&self) -> bool {
        self.read(|s| s.released).unwrap_or(true)
    }

    /// Changes the weight; every slice of the budget is re-sized. No effect once released.
    pub fn set_weight(&self, weight: u32) {
        {
            let mut state = lock(&self.handle.shared.state);
            let Some(slice) = state.slices.get_mut(&self.handle.id) else {
                return;
            };
            if slice.released || slice.weight == weight {
                return;
            }
            slice.weight = weight;
        }
        redistribute(&self.handle.shared);
    }

    /// Registers a consumer that is asked to evict when bytes are needed. The slice keeps only
    /// a weak reference; the consumer is detached when the returned [`Attachment`] is dropped.
    pub fn attach<C: ByteConsumer + 'static>(&self, consumer: &Arc<C>) -> Attachment {
        let weak: Weak<dyn ByteConsumer> = Arc::downgrade(consumer) as Weak<dyn ByteConsumer>;
        let id = {
            let mut state = lock(&self.handle.shared.state);
            let id = ConsumerId(state.next_id);
            state.next_id += 1;
            if let Some(slice) = state.slices.get_mut(&self.handle.id) {
                slice.consumers.push((id, weak));
            }
            id
        };
        let shared = Arc::downgrade(&self.handle.shared);
        let slice_id = self.handle.id;
        Attachment {
            id,
            _release: Release::new(move || {
                if let Some(shared) = shared.upgrade()
                    && let Some(slice) = lock(&shared.state).slices.get_mut(&slice_id)
                {
                    slice.consumers.retain(|(c, _)| *c != id);
                }
            }),
        }
    }

    /// Reserves `bytes`, evicting from `requester` first and then from the largest other
    /// consumer. Returns `false` (and reserves nothing) when `bytes` exceeds `limit` or eviction
    /// cannot free enough.
    pub fn acquire(&self, bytes: u64, requester: Option<ConsumerId>) -> bool {
        let shared = &self.handle.shared;
        let id = self.handle.id;
        let Some(limit) = self.read(|s| s.limit) else {
            return false;
        };
        if bytes > limit {
            return false;
        }
        if !reclaim(shared, id, limit - bytes, requester) {
            return false;
        }
        if let Some(slice) = lock(&shared.state).slices.get_mut(&id) {
            slice.used += bytes;
            return true;
        }
        false
    }

    /// Returns `bytes` previously acquired (never below zero).
    pub fn free(&self, bytes: u64) {
        if let Some(slice) = lock(&self.handle.shared.state)
            .slices
            .get_mut(&self.handle.id)
        {
            slice.used = slice.used.saturating_sub(bytes);
        }
    }

    /// Gives the slice back: its limit becomes 0 (consumers are emptied) and the others grow.
    /// Idempotent.
    pub fn release(&self) {
        release_slice(&self.handle.shared, self.handle.id);
    }
}

impl fmt::Debug for ByteBudgetSlice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ByteBudgetSlice")
            .field("owner", &self.owner())
            .field("weight", &self.weight())
            .field("limit", &self.limit())
            .field("used", &self.used())
            .finish()
    }
}

fn release_slice(shared: &Shared, id: u64) {
    {
        let mut state = lock(&shared.state);
        let Some(slice) = state.slices.get_mut(&id) else {
            return;
        };
        if slice.released {
            return;
        }
        slice.released = true;
        state.live.retain(|(i, _)| *i != id);
    }
    // Empty the released slice before the others grow into its bytes.
    set_limit(shared, id, 0);
    redistribute(shared);
}

fn redistribute(shared: &Shared) {
    let plan = {
        let state = lock(&shared.state);
        let weights: Vec<(u64, u64, u64)> = state
            .live
            .iter()
            .filter_map(|(id, _)| {
                state
                    .slices
                    .get(id)
                    .map(|s| (*id, u64::from(s.weight), s.limit))
            })
            .collect();
        let sum: u64 = weights.iter().map(|(_, w, _)| w).sum();
        let mut plan: Vec<(u64, u64, i128)> = weights
            .into_iter()
            .map(|(id, weight, old)| {
                let limit = if sum == 0 {
                    0
                } else {
                    let share = u128::from(state.total) * u128::from(weight) / u128::from(sum);
                    u64::try_from(share).unwrap_or(u64::MAX)
                };
                (id, limit, i128::from(limit) - i128::from(old))
            })
            .collect();
        // Shrink first so the sum of limits never exceeds the total, even transiently.
        plan.sort_by_key(|(_, _, delta)| *delta);
        plan
    };
    for (id, limit, _) in plan {
        set_limit(shared, id, limit);
    }
}

fn set_limit(shared: &Shared, id: u64, limit: u64) {
    if let Some(slice) = lock(&shared.state).slices.get_mut(&id) {
        slice.limit = limit;
    }
    reclaim(shared, id, limit, None);
}

/// Evicts until `used <= target`; returns whether that was reached.
fn reclaim(shared: &Shared, id: u64, target: u64, requester: Option<ConsumerId>) -> bool {
    let mut requester = requester;
    loop {
        let (before, consumers) = {
            let state = lock(&shared.state);
            let Some(slice) = state.slices.get(&id) else {
                return false;
            };
            if slice.used <= target {
                return true;
            }
            let consumers: Vec<(ConsumerId, Arc<dyn ByteConsumer>)> = slice
                .consumers
                .iter()
                .filter_map(|(c, weak)| weak.upgrade().map(|consumer| (*c, consumer)))
                .collect();
            (slice.used, consumers)
        };
        let Some((victim_id, victim)) = pick_victim(&consumers, requester) else {
            return false;
        };
        let evicted = victim.evict();
        let after = lock(&shared.state).slices.get(&id).map_or(0, |s| s.used);
        // A consumer that reports an eviction without freeing bytes would loop forever.
        if !evicted || after >= before {
            if requester == Some(victim_id) {
                requester = None;
            } else {
                return false;
            }
        }
    }
}

fn pick_victim(
    consumers: &[(ConsumerId, Arc<dyn ByteConsumer>)],
    requester: Option<ConsumerId>,
) -> Option<(ConsumerId, Arc<dyn ByteConsumer>)> {
    if let Some(r) = requester
        && let Some((c, consumer)) = consumers.iter().find(|(c, _)| *c == r)
        && consumer.bytes() > 0
    {
        return Some((*c, Arc::clone(consumer)));
    }
    // The first consumer with the most bytes (strictly greater wins, as in TypeScript).
    let mut best: Option<(u64, usize)> = None;
    for (i, (_, consumer)) in consumers.iter().enumerate() {
        let bytes = consumer.bytes();
        if bytes > 0 && best.is_none_or(|(b, _)| bytes > b) {
            best = Some((bytes, i));
        }
    }
    best.and_then(|(_, i)| consumers.get(i))
        .map(|(c, consumer)| (*c, Arc::clone(consumer)))
}

type SizeOf<V> = Box<dyn Fn(&V) -> u64 + Send + Sync>;
type OnEvict<K, V> = Box<dyn Fn(&K, &V) + Send + Sync>;

struct CoreState<K, V> {
    map: LinkedMap<K, (V, u64)>,
    bytes: u64,
    disposed: bool,
}

struct LruCore<K, V> {
    slice: ByteBudgetSlice,
    size_of: SizeOf<V>,
    on_evict: Option<OnEvict<K, V>>,
    state: Mutex<CoreState<K, V>>,
}

impl<K: Hash + Eq + Clone + Send, V: Send> ByteConsumer for LruCore<K, V> {
    fn bytes(&self) -> u64 {
        lock(&self.state).bytes
    }

    fn evict(&self) -> bool {
        loop {
            let popped = {
                let mut state = lock(&self.state);
                let popped = state.map.pop_front();
                if let Some((_, (_, size))) = &popped {
                    state.bytes -= size;
                }
                popped
            };
            let Some((key, (value, size))) = popped else {
                return false;
            };
            self.slice.free(size);
            if let Some(on_evict) = &self.on_evict {
                on_evict(&key, &value);
            }
            if size > 0 {
                return true;
            }
        }
    }
}

/// An LRU cache bounded by the bytes of its [`ByteBudgetSlice`] (shared with any other
/// consumers of the slice). Its bytes are always accounted in the slice, so it never holds more
/// than the slice's limit; when the slice shrinks, least recently used entries are evicted.
///
/// Dropping the cache disposes it (its bytes go back to the slice).
pub struct ByteBoundedLru<K, V> {
    core: Arc<LruCore<K, V>>,
    attachment: Mutex<Option<Attachment>>,
}

impl<K, V> ByteBoundedLru<K, V>
where
    K: Hash + Eq + Clone + Send + 'static,
    V: Clone + Send + 'static,
{
    /// A cache in `slice`; `size_of` gives a value's weight in bytes.
    pub fn new(
        slice: &ByteBudgetSlice,
        size_of: impl Fn(&V) -> u64 + Send + Sync + 'static,
    ) -> Self {
        Self::build(slice, Box::new(size_of), None)
    }

    /// A cache in `slice` calling `on_evict` for entries evicted to make room (not for
    /// `delete`, `clear` or overwrite).
    pub fn with_on_evict(
        slice: &ByteBudgetSlice,
        size_of: impl Fn(&V) -> u64 + Send + Sync + 'static,
        on_evict: impl Fn(&K, &V) + Send + Sync + 'static,
    ) -> Self {
        Self::build(slice, Box::new(size_of), Some(Box::new(on_evict)))
    }

    fn build(slice: &ByteBudgetSlice, size_of: SizeOf<V>, on_evict: Option<OnEvict<K, V>>) -> Self {
        let core = Arc::new(LruCore {
            slice: slice.clone(),
            size_of,
            on_evict,
            state: Mutex::new(CoreState {
                map: LinkedMap::new(),
                bytes: 0,
                disposed: false,
            }),
        });
        let attachment = slice.attach(&core);
        Self {
            core,
            attachment: Mutex::new(Some(attachment)),
        }
    }

    /// Bytes held.
    pub fn bytes(&self) -> u64 {
        lock(&self.core.state).bytes
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        lock(&self.core.state).map.len()
    }

    /// Whether the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The value for `key`, marking it most recently used.
    pub fn get(&self, key: &K) -> Option<V> {
        lock(&self.core.state)
            .map
            .get_refresh(key)
            .map(|(v, _)| v.clone())
    }

    /// The value for `key` without changing recency.
    pub fn peek(&self, key: &K) -> Option<V> {
        lock(&self.core.state).map.peek(key).map(|(v, _)| v.clone())
    }

    /// Whether `key` is present.
    pub fn has(&self, key: &K) -> bool {
        lock(&self.core.state).map.contains_key(key)
    }

    /// Stores `value`, evicting least recently used entries (this cache first, then the slice's
    /// largest other consumer) to make room. A previous value for `key` is always removed.
    /// Returns `false` (storing nothing) when the value does not fit in the slice or the cache
    /// is disposed.
    pub fn set(&self, key: K, value: V) -> bool {
        // A disposed cache is detached: bytes it acquired could never be reclaimed by the slice.
        if lock(&self.core.state).disposed {
            return false;
        }
        let size = (self.core.size_of)(&value);
        self.delete(&key);
        let requester = lock(&self.attachment).as_ref().map(Attachment::id);
        if !self.core.slice.acquire(size, requester) {
            return false;
        }
        let mut freed = 0;
        let stored = {
            let mut state = lock(&self.core.state);
            if state.disposed {
                freed = size;
                false
            } else {
                if let Some((_, old)) = state.map.insert_back(key, (value, size)) {
                    state.bytes -= old;
                    freed = old;
                }
                state.bytes += size;
                true
            }
        };
        if freed > 0 {
            self.core.slice.free(freed);
        }
        stored
    }

    /// Removes `key`; returns whether it was present.
    pub fn delete(&self, key: &K) -> bool {
        let removed = {
            let mut state = lock(&self.core.state);
            let removed = state.map.remove(key);
            if let Some((_, size)) = &removed {
                state.bytes -= size;
            }
            removed
        };
        match removed {
            Some((_, size)) => {
                self.core.slice.free(size);
                true
            }
            None => false,
        }
    }

    /// Removes every entry and returns their bytes to the slice.
    pub fn clear(&self) {
        let bytes = {
            let mut state = lock(&self.core.state);
            state.map.clear();
            std::mem::take(&mut state.bytes)
        };
        self.core.slice.free(bytes);
    }

    /// Evicts least recently used entries until bytes have been freed (what the slice calls).
    /// Zero-sized entries at the head are evicted on the way; they free nothing on their own.
    /// Returns `false` when no bytes could be freed (the cache is empty afterwards).
    pub fn evict(&self) -> bool {
        self.core.evict()
    }

    /// Clears the cache and detaches it from its slice; later `set` calls store nothing.
    /// Idempotent.
    pub fn dispose(&self) {
        lock(&self.core.state).disposed = true;
        self.clear();
        let attachment = lock(&self.attachment).take();
        drop(attachment);
    }
}

impl<K, V> Drop for ByteBoundedLru<K, V> {
    fn drop(&mut self) {
        let bytes = {
            let mut state = lock(&self.core.state);
            state.disposed = true;
            state.map.clear();
            std::mem::take(&mut state.bytes)
        };
        self.core.slice.free(bytes);
        let attachment = lock(&self.attachment).take();
        drop(attachment);
    }
}

impl<K, V> fmt::Debug for ByteBoundedLru<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.core.state);
        f.debug_struct("ByteBoundedLru")
            .field("len", &state.map.len())
            .field("bytes", &state.bytes)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[expect(
        clippy::ptr_arg,
        reason = "used as the `Fn(&V) -> u64` of a `String` cache"
    )]
    fn len(s: &String) -> u64 {
        s.len() as u64
    }

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "used as the `Fn(&V) -> u64` of a `u64` cache"
    )]
    fn id(n: &u64) -> u64 {
        *n
    }

    fn s(x: &str) -> String {
        x.to_owned()
    }

    fn lru(slice: &ByteBudgetSlice) -> ByteBoundedLru<String, String> {
        ByteBoundedLru::new(slice, len)
    }

    struct Fixed {
        bytes: u64,
        evicts: bool,
        asked: Mutex<u32>,
    }

    impl Fixed {
        fn new(bytes: u64, evicts: bool) -> Arc<Self> {
            Arc::new(Self {
                bytes,
                evicts,
                asked: Mutex::new(0),
            })
        }
    }

    impl ByteConsumer for Fixed {
        fn bytes(&self) -> u64 {
            self.bytes
        }
        fn evict(&self) -> bool {
            *self.asked.lock().unwrap() += 1;
            self.evicts
        }
    }

    #[test]
    fn splits_the_total_by_weight_floored() {
        let budget = ByteBudget::new(1000);
        let a = budget.reserve("a", 1);
        assert_eq!(a.limit(), 1000);
        let b = budget.reserve("b", 2);
        assert_eq!(a.limit(), 333);
        assert_eq!(b.limit(), 666);
        assert_eq!(budget.slices(), [a.clone(), b.clone()]);
        assert_eq!(budget.total_bytes(), 1000);
        assert_eq!(a.owner(), "a");
    }

    #[test]
    fn redistributes_on_set_weight_release_and_resize() {
        let budget = ByteBudget::new(900);
        let a = budget.reserve("a", 1);
        let b = budget.reserve("b", 1);
        let c = budget.reserve("c", 1);
        assert_eq!([a.limit(), b.limit(), c.limit()], [300, 300, 300]);
        a.set_weight(4);
        assert_eq!([a.limit(), b.limit(), c.limit()], [600, 150, 150]);
        assert_eq!(a.weight(), 4);
        b.release();
        assert!(b.is_released());
        assert_eq!(b.limit(), 0);
        assert_eq!(b.weight(), 0);
        assert_eq!([a.limit(), c.limit()], [720, 180]);
        budget.resize(100);
        assert_eq!([a.limit(), c.limit()], [80, 20]);
        assert_eq!(budget.slices(), [a.clone(), c.clone()]);
    }

    #[test]
    fn gives_every_slice_0_when_all_weights_are_0() {
        let budget = ByteBudget::new(100);
        let a = budget.reserve("a", 0);
        assert_eq!(a.limit(), 0);
        assert!(!a.acquire(1, None));
        assert!(a.acquire(0, None));
    }

    #[test]
    fn set_weight_with_the_same_weight_or_after_release_is_a_no_op() {
        let budget = ByteBudget::new(100);
        let a = budget.reserve("a", 1);
        a.set_weight(1);
        a.release();
        a.release();
        a.set_weight(5);
        assert_eq!(a.limit(), 0);
        assert_eq!(budget.slices().len(), 0);
    }

    #[test]
    fn set_weight_with_the_same_weight_asks_no_consumer_to_evict() {
        let budget = ByteBudget::new(10);
        let s = budget.reserve("s", 1);
        assert!(s.acquire(10, None));
        let stuck = Fixed::new(10, false);
        let _att = s.attach(&stuck);
        budget.resize(5);
        let asked = *stuck.asked.lock().unwrap();
        assert_eq!(asked, 1);
        s.set_weight(1);
        assert_eq!(*stuck.asked.lock().unwrap(), asked);
    }

    #[test]
    fn dropping_the_last_handle_releases_the_slice() {
        let budget = ByteBudget::new(100);
        let a = budget.reserve("a", 1);
        let b = budget.reserve("b", 1);
        assert_eq!(a.limit(), 50);
        drop(b);
        assert_eq!(a.limit(), 100);
        assert_eq!(budget.slices(), [a]);
    }

    #[test]
    fn acquire_refuses_more_than_the_limit_and_free_never_goes_negative() {
        let budget = ByteBudget::new(10);
        let s = budget.reserve("s", 1);
        assert!(!s.acquire(11, None));
        assert!(s.acquire(6, None));
        assert_eq!(s.used(), 6);
        assert!(!s.acquire(5, None));
        s.free(100);
        assert_eq!(s.used(), 0);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn a_consumer_that_claims_to_evict_without_freeing_cannot_loop_forever() {
        let budget = ByteBudget::new(10);
        let s = budget.reserve("s", 1);
        assert!(s.acquire(10, None));
        let liar = Fixed::new(10, true);
        let att = s.attach(&liar);
        assert!(!s.acquire(1, None));
        assert!(!s.acquire(1, Some(att.id())));
    }

    #[test]
    fn a_requester_that_cannot_evict_falls_back_to_the_other_consumers() {
        let budget = ByteBudget::new(10);
        let s = budget.reserve("s", 1);
        let other = lru(&s);
        other.set("k".to_owned(), "12345678".to_owned());
        let stuck = Fixed::new(5, false);
        let att = s.attach(&stuck);
        assert!(s.acquire(4, Some(att.id())));
        assert_eq!(other.len(), 0);
    }

    #[test]
    fn a_disposed_cache_is_emptied_detached_and_stores_nothing_more() {
        let budget = ByteBudget::new(10);
        let sl = budget.reserve("s", 1);
        let cache = lru(&sl);
        cache.set(s("a"), s("1234567890"));
        cache.dispose();
        cache.dispose();
        assert_eq!(sl.used(), 0);
        assert!(!cache.set(s("b"), s("x")));
        assert!(!cache.has(&s("b")));
        assert_eq!(sl.used(), 0);
        assert!(sl.acquire(10, None));
    }

    #[test]
    fn evicts_least_recently_used_entries_to_stay_within_the_slice() {
        let budget = ByteBudget::new(10);
        let evicted: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let e = evicted.clone();
        let cache = ByteBoundedLru::with_on_evict(
            &budget.reserve("s", 1),
            len,
            move |k: &String, v: &String| {
                e.lock().unwrap().push((k.clone(), v.clone()));
            },
        );
        assert!(cache.set(s("a"), s("aaaa")));
        assert!(cache.set(s("b"), s("bbbb")));
        assert_eq!(cache.get(&s("a")), Some(s("aaaa")));
        assert!(cache.set(s("c"), s("cccc")));
        assert!(!cache.has(&s("b")));
        assert_eq!(cache.peek(&s("a")), Some(s("aaaa")));
        assert_eq!(cache.bytes(), 8);
        assert_eq!(cache.len(), 2);
        assert_eq!(*evicted.lock().unwrap(), [(s("b"), s("bbbb"))]);
    }

    #[test]
    fn refuses_values_larger_than_the_slice_and_drops_the_old_value_for_that_key() {
        let budget = ByteBudget::new(5);
        let cache = lru(&budget.reserve("s", 1));
        cache.set(s("k"), s("abc"));
        assert!(!cache.set(s("k"), s("abcdef")));
        assert!(!cache.has(&s("k")));
        assert_eq!(cache.bytes(), 0);
    }

    #[test]
    fn overwrite_replaces_the_bytes_of_the_old_value() {
        let budget = ByteBudget::new(10);
        let slice = budget.reserve("s", 1);
        let cache = lru(&slice);
        cache.set(s("k"), s("123456"));
        cache.set(s("k"), s("12"));
        assert_eq!(cache.bytes(), 2);
        assert_eq!(slice.used(), 2);
    }

    #[test]
    fn zero_sized_values_are_stored() {
        let cache = lru(&ByteBudget::new(0).reserve("s", 1));
        assert!(cache.set(s("e"), s("")));
        assert_eq!(cache.get(&s("e")), Some(s("")));
        assert_eq!(cache.get(&s("missing")), None);
    }

    #[test]
    fn delete_and_clear_return_bytes_to_the_slice() {
        let slice = ByteBudget::new(10).reserve("s", 1);
        let cache = lru(&slice);
        cache.set(s("a"), s("aa"));
        cache.set(s("b"), s("bbb"));
        assert!(cache.delete(&s("a")));
        assert!(!cache.delete(&s("a")));
        assert_eq!(slice.used(), 3);
        cache.clear();
        assert_eq!(slice.used(), 0);
        assert_eq!(cache.len(), 0);
        assert!(!cache.evict());
    }

    #[test]
    fn two_caches_share_one_slice_the_requester_evicts_itself_first_then_the_largest_other() {
        let slice = ByteBudget::new(10).reserve("session", 1);
        let diffs = lru(&slice);
        let blobs = lru(&slice);
        diffs.set(s("d1"), s("1234"));
        blobs.set(s("b1"), s("123"));
        blobs.set(s("b2"), s("123"));
        assert_eq!(slice.used(), 10);
        diffs.set(s("d2"), s("12"));
        assert!(!diffs.has(&s("d1")));
        assert_eq!(blobs.len(), 2);
        blobs.set(s("b3"), s("12345"));
        assert!(blobs.has(&s("b3")));
        assert!(slice.used() <= slice.limit());
        assert_eq!(diffs.bytes() + blobs.bytes(), slice.used());
    }

    #[test]
    fn shrinking_a_slice_evicts_until_it_fits_again() {
        let budget = ByteBudget::new(100);
        let a = budget.reserve("a", 1);
        let cache: ByteBoundedLru<u32, String> = ByteBoundedLru::new(&a, len);
        for i in 0..10 {
            cache.set(i, s("0123456789"));
        }
        assert_eq!(a.used(), 100);
        let b = budget.reserve("b", 3);
        assert_eq!(a.limit(), 25);
        assert!(a.used() <= 25);
        assert_eq!((0..10).filter(|i| cache.has(i)).collect::<Vec<_>>(), [8, 9]);
        assert_eq!(b.limit(), 75);
    }

    #[test]
    fn releasing_the_slice_empties_its_caches() {
        let budget = ByteBudget::new(100);
        let sl = budget.reserve("s", 1);
        let cache: ByteBoundedLru<u32, String> = ByteBoundedLru::new(&sl, len);
        cache.set(1, s("abc"));
        sl.release();
        assert_eq!(cache.len(), 0);
        assert!(!cache.set(2, s("x")));
    }

    #[test]
    fn a_released_attachment_is_never_asked_to_evict() {
        let sl = ByteBudget::new(10).reserve("s", 1);
        let consumer = Fixed::new(10, false);
        drop(sl.attach(&consumer));
        assert!(sl.acquire(10, None));
        assert!(!sl.acquire(1, None));
        assert_eq!(*consumer.asked.lock().unwrap(), 0);
    }

    #[test]
    fn an_oversized_acquire_evicts_nothing() {
        let sl = ByteBudget::new(10).reserve("s", 1);
        let cache = lru(&sl);
        cache.set(s("a"), s("12345"));
        let requester = cache
            .attachment
            .lock()
            .unwrap()
            .as_ref()
            .map(Attachment::id);
        assert!(!sl.acquire(11, requester));
        assert!(cache.has(&s("a")));
    }

    #[test]
    fn without_a_requester_the_largest_consumer_is_evicted_first() {
        let sl = ByteBudget::new(12).reserve("s", 1);
        let small = lru(&sl);
        let big = lru(&sl);
        let mid = lru(&sl);
        small.set(s("s"), s("12"));
        big.set(s("b1"), s("1234"));
        big.set(s("b2"), s("1234"));
        mid.set(s("m"), s("12"));
        assert!(sl.acquire(3, None));
        assert!(!big.has(&s("b1")));
        assert!(big.has(&s("b2")));
        assert_eq!(small.len() + mid.len(), 2);
    }

    #[test]
    fn budget_used_sums_the_slices() {
        let budget = ByteBudget::new(100);
        let a = lru(&budget.reserve("a", 1));
        let b = lru(&budget.reserve("b", 1));
        a.set(s("x"), s("123"));
        b.set(s("y"), s("12345"));
        assert_eq!(budget.used(), 8);
    }

    #[test]
    fn peek_of_a_missing_key_is_none() {
        let cache = lru(&ByteBudget::new(1).reserve("s", 1));
        assert_eq!(cache.peek(&s("nope")), None);
    }

    #[test]
    fn shrinks_before_it_grows_so_limits_never_exceed_the_total_even_during_eviction() {
        let budget = ByteBudget::new(100);
        let a = budget.reserve("a", 1);
        let sums: Arc<Mutex<Vec<u64>>> = Arc::default();
        let (b2, s2) = (budget.clone(), sums.clone());
        let cache: ByteBoundedLru<u64, u64> = ByteBoundedLru::with_on_evict(&a, id, move |_, _| {
            s2.lock()
                .unwrap()
                .push(b2.slices().iter().map(ByteBudgetSlice::limit).sum());
        });
        for i in 0..10 {
            cache.set(i, 10);
        }
        let _b = budget.reserve("b", 9);
        let sums = sums.lock().unwrap();
        assert!(!sums.is_empty());
        assert!(sums.iter().all(|&sum| sum <= 100));
    }

    #[test]
    fn shrinks_a_slice_before_growing_one_that_was_reserved_earlier() {
        let budget = ByteBudget::new(100);
        let a = budget.reserve("a", 1);
        let b = budget.reserve("b", 1);
        let held: Arc<Mutex<Vec<u64>>> = Arc::default();
        let (a2, b2, h2) = (a.clone(), b.clone(), held.clone());
        let cache: ByteBoundedLru<u64, u64> = ByteBoundedLru::with_on_evict(&b, id, move |_, _| {
            h2.lock().unwrap().push(a2.limit() + b2.used());
        });
        for i in 0..5 {
            cache.set(i, 10);
        }
        a.set_weight(9);
        let held = held.lock().unwrap().clone();
        assert_eq!(held.len(), 4);
        assert!(held.iter().all(|&bytes| bytes <= 100));
        assert_eq!([a.limit(), b.limit(), b.used()], [90, 10, 10]);
    }

    #[test]
    fn a_shrinking_slice_evicts_past_zero_sized_entries_at_the_head_of_the_lru() {
        let budget = ByteBudget::new(2);
        let a = budget.reserve("a", 1);
        let b = budget.reserve("b", 2);
        let evicted: Arc<Mutex<Vec<u64>>> = Arc::default();
        let e = evicted.clone();
        let cache: ByteBoundedLru<u64, u64> = ByteBoundedLru::with_on_evict(&b, id, move |k, _| {
            e.lock().unwrap().push(*k);
        });
        assert!(cache.set(0, 0));
        assert!(cache.set(1, 1));
        a.set_weight(3);
        assert_eq!([b.limit(), b.used(), cache.len() as u64], [0, 0, 0]);
        assert_eq!(*evicted.lock().unwrap(), [0, 1]);
    }

    #[test]
    fn evict_frees_bytes_or_empties_the_cache() {
        let cache: ByteBoundedLru<u64, u64> =
            ByteBoundedLru::new(&ByteBudget::new(10).reserve("s", 1), id);
        cache.set(0, 0);
        cache.set(1, 0);
        cache.set(2, 3);
        cache.set(3, 0);
        assert!(cache.evict());
        assert_eq!((cache.len(), cache.bytes()), (1, 0));
        assert!(!cache.evict());
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn empties_a_released_slice_before_the_others_grow_into_its_bytes() {
        let budget = ByteBudget::new(100);
        let a = budget.reserve("a", 1);
        let b = budget.reserve("b", 1);
        let held: Arc<Mutex<Vec<u64>>> = Arc::default();
        let (a2, b2, h2) = (a.clone(), b.clone(), held.clone());
        let cache: ByteBoundedLru<u64, u64> = ByteBoundedLru::with_on_evict(&b, id, move |_, _| {
            h2.lock().unwrap().push(a2.limit() + b2.used());
        });
        for i in 0..5 {
            cache.set(i, 10);
        }
        b.release();
        let held = held.lock().unwrap().clone();
        assert_eq!(held.len(), 5);
        assert!(held.iter().all(|&bytes| bytes <= 100));
        assert_eq!([a.limit(), b.limit(), cache.len() as u64], [100, 0, 0]);
    }

    #[test]
    fn dropping_a_cache_returns_its_bytes() {
        let sl = ByteBudget::new(10).reserve("s", 1);
        let cache = lru(&sl);
        cache.set(s("a"), s("123"));
        assert_eq!(sl.used(), 3);
        drop(cache);
        assert_eq!(sl.used(), 0);
    }

    #[test]
    fn a_slice_that_shrinks_by_fewer_bytes_than_another_grows_still_shrinks_first() {
        // Ordering by the change of limit, not by its size: a grows 10 -> 18 while b shrinks
        // 90 -> 81, so b must evict before a's limit grows.
        let budget = ByteBudget::new(100);
        let a = budget.reserve("a", 1);
        let b = budget.reserve("b", 9);
        let held: Arc<Mutex<Vec<u64>>> = Arc::default();
        let (a2, b2, h2) = (a.clone(), b.clone(), held.clone());
        let cache: ByteBoundedLru<u64, u64> = ByteBoundedLru::with_on_evict(&b, id, move |_, _| {
            h2.lock().unwrap().push(a2.limit() + b2.used());
        });
        for i in 0..90 {
            cache.set(i, 1);
        }
        a.set_weight(2);
        let held = held.lock().unwrap().clone();
        assert_eq!(held.len(), 9);
        assert!(held.iter().all(|&bytes| bytes <= 100), "{held:?}");
        assert_eq!([a.limit(), b.limit(), b.used()], [18, 81, 81]);
    }

    #[test]
    fn detaching_one_consumer_keeps_the_others_attached() {
        let sl = ByteBudget::new(10).reserve("s", 1);
        assert!(sl.acquire(10, None));
        let first = Fixed::new(5, false);
        let second = Fixed::new(5, false);
        let first_att = sl.attach(&first);
        let second_att = sl.attach(&second);
        assert_ne!(first_att.id(), second_att.id());
        drop(first_att);
        assert!(!sl.acquire(1, None));
        assert_eq!(*first.asked.lock().unwrap(), 0);
        assert_eq!(*second.asked.lock().unwrap(), 1);
    }

    #[test]
    fn a_requester_or_consumer_without_bytes_is_never_asked_to_evict() {
        let sl = ByteBudget::new(10).reserve("s", 1);
        assert!(sl.acquire(10, None));
        let empty = Fixed::new(0, true);
        let att = sl.attach(&empty);
        assert!(!sl.acquire(1, Some(att.id())));
        assert!(!sl.acquire(1, None));
        assert_eq!(*empty.asked.lock().unwrap(), 0);
        let other = Fixed::new(5, false);
        let _other_att = sl.attach(&other);
        assert!(!sl.acquire(1, Some(att.id())));
        assert_eq!(*empty.asked.lock().unwrap(), 0);
        assert_eq!(*other.asked.lock().unwrap(), 1);
    }

    #[test]
    fn of_equally_large_consumers_the_first_attached_is_asked() {
        let sl = ByteBudget::new(10).reserve("s", 1);
        assert!(sl.acquire(10, None));
        let first = Fixed::new(5, false);
        let second = Fixed::new(5, false);
        let _a = sl.attach(&first);
        let _b = sl.attach(&second);
        assert!(!sl.acquire(1, None));
        assert_eq!(*first.asked.lock().unwrap(), 1);
        assert_eq!(*second.asked.lock().unwrap(), 0);
    }

    #[test]
    fn a_set_of_the_same_key_from_an_eviction_callback_keeps_the_accounting() {
        // The callback stores `k` while the outer `set("k")` is acquiring its bytes, so the
        // outer insert replaces a value it did not delete itself.
        let sl = ByteBudget::new(10).reserve("s", 1);
        let cell: Arc<std::sync::OnceLock<Weak<ByteBoundedLru<String, String>>>> = Arc::default();
        let c2 = Arc::clone(&cell);
        let cache = Arc::new(ByteBoundedLru::with_on_evict(
            &sl,
            len,
            move |k: &String, _| {
                if k == "a"
                    && let Some(cache) = c2.get().and_then(Weak::upgrade)
                {
                    assert!(cache.set(s("k"), s("12")));
                }
            },
        ));
        assert!(cell.set(Arc::downgrade(&cache)).is_ok());
        assert!(cache.set(s("a"), s("12345")));
        assert!(cache.set(s("k"), s("12345678")));
        assert_eq!(cache.get(&s("k")), Some(s("12345678")));
        assert_eq!((cache.len(), cache.bytes(), sl.used()), (1, 8, 8));
    }

    #[test]
    fn debug_shows_sizes_and_never_entries() {
        let budget = ByteBudget::new(10);
        let sl = budget.reserve("s", 1);
        let cache = lru(&sl);
        assert!(cache.is_empty());
        cache.set(s("key"), s("value"));
        assert!(!cache.is_empty());
        assert_eq!(
            format!("{budget:?}"),
            "ByteBudget { total_bytes: 10, used: 5 }"
        );
        assert_eq!(
            format!("{sl:?}"),
            "ByteBudgetSlice { owner: \"s\", weight: 1, limit: 10, used: 5 }"
        );
        assert_eq!(
            format!("{cache:?}"),
            "ByteBoundedLru { len: 1, bytes: 5, .. }"
        );
    }

    #[derive(Debug, Clone)]
    enum Op {
        Set { cache: usize, key: u64, size: u64 },
        Get { cache: usize, key: u64 },
        Delete { cache: usize, key: u64 },
        Clear { cache: usize },
        Weight { slice: usize, weight: u32 },
        Reserve { weight: u32 },
        Release { slice: usize },
        Resize { total: u64 },
    }

    fn arb_op() -> impl Strategy<Value = Op> {
        prop_oneof![
            6 => (0usize..=5, 0u64..=20, 0u64..=300)
                .prop_map(|(cache, key, size)| Op::Set { cache, key, size }),
            2 => (0usize..=5, 0u64..=20).prop_map(|(cache, key)| Op::Get { cache, key }),
            1 => (0usize..=5, 0u64..=20).prop_map(|(cache, key)| Op::Delete { cache, key }),
            1 => (0usize..=5).prop_map(|cache| Op::Clear { cache }),
            2 => (0usize..=3, 0u32..=10).prop_map(|(slice, weight)| Op::Weight { slice, weight }),
            1 => (0u32..=10).prop_map(|weight| Op::Reserve { weight }),
            1 => (0usize..=3).prop_map(|slice| Op::Release { slice }),
            1 => (0u64..=2000).prop_map(|total| Op::Resize { total }),
        ]
    }

    proptest! {
        #[test]
        fn no_slice_ever_exceeds_its_limit_limits_never_exceed_the_total_and_accounting_is_exact(
            total in 0u64..=2000,
            ops in prop::collection::vec(arb_op(), 0..=120),
        ) {
            let budget = ByteBudget::new(total);
            let mut slices = vec![budget.reserve("s0", 1), budget.reserve("s1", 2)];
            // Two caches per slice, sharing it (diffs + blobs of one session).
            let mut caches: Vec<(ByteBudgetSlice, ByteBoundedLru<u64, u64>)> = Vec::new();
            for slice in &slices {
                for _ in 0..2 {
                    caches.push((slice.clone(), ByteBoundedLru::new(slice, id)));
                }
            }
            for op in ops {
                match op {
                    Op::Set { cache, key, size } => {
                        let (_, c) = &caches[cache % caches.len()];
                        if c.set(key, size) {
                            prop_assert_eq!(c.peek(&key), Some(size));
                        } else {
                            prop_assert!(!c.has(&key));
                        }
                    }
                    Op::Get { cache, key } => {
                        caches[cache % caches.len()].1.get(&key);
                    }
                    Op::Delete { cache, key } => {
                        caches[cache % caches.len()].1.delete(&key);
                    }
                    Op::Clear { cache } => caches[cache % caches.len()].1.clear(),
                    Op::Weight { slice, weight } => slices[slice % slices.len()].set_weight(weight),
                    Op::Reserve { weight } => {
                        let slice = budget.reserve(format!("s{}", slices.len()), weight);
                        for _ in 0..2 {
                            caches.push((slice.clone(), ByteBoundedLru::new(&slice, id)));
                        }
                        slices.push(slice);
                    }
                    Op::Release { slice } => slices[slice % slices.len()].release(),
                    Op::Resize { total } => budget.resize(total),
                }
                let mut sum_limits = 0;
                for s in budget.slices() {
                    sum_limits += s.limit();
                    prop_assert!(s.used() <= s.limit());
                    let held: u64 = caches
                        .iter()
                        .filter(|(cs, _)| *cs == s)
                        .map(|(_, c)| c.bytes())
                        .sum();
                    prop_assert_eq!(s.used(), held);
                }
                prop_assert!(sum_limits <= budget.total_bytes());
                for s in slices.iter().filter(|s| s.is_released()) {
                    prop_assert_eq!(s.used(), 0);
                }
            }
        }

        #[test]
        fn redistribution_is_proportional_limits_differ_from_the_exact_share_by_less_than_1_byte(
            total in 0u64..=1_000_000,
            weights in prop::collection::vec(1u32..=100, 1..=8),
        ) {
            let budget = ByteBudget::new(total);
            let slices: Vec<_> = weights
                .iter()
                .enumerate()
                .map(|(i, w)| budget.reserve(format!("s{i}"), *w))
                .collect();
            let sum: u64 = weights.iter().map(|w| u64::from(*w)).sum();
            for (s, w) in slices.iter().zip(&weights) {
                // limit = floor(exact) <=> limit * sum <= total * w < (limit + 1) * sum
                let scaled = u128::from(total) * u128::from(*w);
                prop_assert!(u128::from(s.limit()) * u128::from(sum) <= scaled);
                prop_assert!(scaled < (u128::from(s.limit()) + 1) * u128::from(sum));
            }
        }
    }
}
