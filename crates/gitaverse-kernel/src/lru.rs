//! Count-bounded least-recently-used cache. Port of `packages/kernel/src/lru.ts`.

use std::fmt;
use std::hash::Hash;

use crate::error::AppError;
use crate::linked_map::LinkedMap;
use crate::result::Result;

type OnEvict<K, V> = Box<dyn FnMut(K, V) + Send>;

/// A map holding at most `max` entries; [`get`](Self::get) and [`set`](Self::set) mark an entry
/// as most recently used and inserting beyond `max` evicts the least recently used one. All
/// operations are O(1).
pub struct Lru<K, V> {
    max: usize,
    map: LinkedMap<K, V>,
    on_evict: Option<OnEvict<K, V>>,
}

impl<K: Hash + Eq + Clone, V> Lru<K, V> {
    /// A cache of capacity `max`.
    ///
    /// # Errors
    ///
    /// `Internal` (a defect) when `max` is 0.
    pub fn new(max: usize) -> Result<Self> {
        if max == 0 {
            return Err(AppError::internal(
                "Invariant failed: Lru max must be a positive integer",
            ));
        }
        Ok(Self {
            max,
            map: LinkedMap::new(),
            on_evict: None,
        })
    }

    /// A cache of capacity `max` calling `on_evict` for entries evicted because of capacity (not
    /// for `delete`, `clear` or overwrite).
    ///
    /// # Errors
    ///
    /// `Internal` (a defect) when `max` is 0.
    pub fn with_on_evict(max: usize, on_evict: impl FnMut(K, V) + Send + 'static) -> Result<Self> {
        let mut lru = Self::new(max)?;
        lru.on_evict = Some(Box::new(on_evict));
        Ok(lru)
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.map.len() == 0
    }

    /// Capacity.
    pub fn max(&self) -> usize {
        self.max
    }

    /// The value for `key`, marking it most recently used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        self.map.get_refresh(key)
    }

    /// The value for `key` without changing recency.
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.map.peek(key)
    }

    /// Whether `key` is present (does not change recency).
    pub fn has(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    /// Stores `value` as the most recently used entry, evicting the oldest beyond capacity.
    pub fn set(&mut self, key: K, value: V) -> &mut Self {
        self.map.insert_back(key, value);
        while self.map.len() > self.max {
            let Some((k, v)) = self.map.pop_front() else {
                break;
            };
            if let Some(on_evict) = self.on_evict.as_mut() {
                on_evict(k, v);
            }
        }
        self
    }

    /// Removes `key`; returns whether it was present.
    pub fn delete(&mut self, key: &K) -> bool {
        self.map.remove(key).is_some()
    }

    /// Removes every entry.
    pub fn clear(&mut self) {
        self.map.clear();
    }

    /// Keys from least to most recently used.
    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.map.keys()
    }
}

impl<K, V> fmt::Debug for Lru<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lru")
            .field("max", &self.max)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use std::sync::{Arc, Mutex};

    type Evicted = Arc<Mutex<Vec<(String, i32)>>>;

    fn tracked(max: usize) -> (Lru<String, i32>, Evicted) {
        let evicted: Evicted = Arc::default();
        let e = evicted.clone();
        let lru = Lru::with_on_evict(max, move |k, v| e.lock().unwrap().push((k, v))).unwrap();
        (lru, evicted)
    }

    fn s(x: &str) -> String {
        x.to_owned()
    }

    #[test]
    fn evicts_the_least_recently_used_entry_beyond_max() {
        let (mut lru, evicted) = tracked(2);
        lru.set(s("a"), 1).set(s("b"), 2);
        assert_eq!(lru.get(&s("a")), Some(&1));
        lru.set(s("c"), 3);
        assert!(!lru.has(&s("b")));
        assert_eq!(lru.keys().cloned().collect::<Vec<_>>(), ["a", "c"]);
        assert_eq!(*evicted.lock().unwrap(), [(s("b"), 2)]);
        assert_eq!(lru.len(), 2);
        assert_eq!(lru.max(), 2);
    }

    #[test]
    fn overwriting_refreshes_recency_without_eviction_callbacks() {
        let (mut lru, evicted) = tracked(2);
        lru.set(s("a"), 1)
            .set(s("b"), 2)
            .set(s("a"), 10)
            .set(s("c"), 3);
        assert_eq!(lru.peek(&s("a")), Some(&10));
        assert!(!lru.has(&s("b")));
        assert_eq!(evicted.lock().unwrap().len(), 1);
    }

    #[test]
    fn peek_and_has_do_not_change_recency() {
        let mut lru = Lru::new(2).unwrap();
        lru.set("a", 1).set("b", 2);
        assert_eq!(lru.peek(&"a"), Some(&1));
        assert!(lru.has(&"a"));
        lru.set("c", 3);
        assert!(!lru.has(&"a"));
    }

    #[test]
    fn get_of_a_missing_key_returns_none_stored_none_values_are_kept() {
        let mut lru: Lru<&str, Option<i32>> = Lru::new(2).unwrap();
        assert_eq!(lru.get(&"x"), None);
        lru.set("u", None).set("v", Some(1));
        assert_eq!(lru.get(&"u"), Some(&None));
        lru.set("w", Some(2));
        assert!(lru.has(&"u"));
        assert!(!lru.has(&"v"));
    }

    #[test]
    fn delete_and_clear() {
        let mut lru = Lru::new(3).unwrap();
        lru.set(1, "a").set(2, "b");
        assert!(lru.delete(&1));
        assert!(!lru.delete(&1));
        lru.clear();
        assert_eq!(lru.len(), 0);
        assert!(lru.is_empty());
    }

    #[test]
    fn max_1_keeps_only_the_latest() {
        let mut lru = Lru::new(1).unwrap();
        lru.set("a", 1).set("b", 2);
        assert_eq!(lru.keys().copied().collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn rejects_max_0() {
        let e = Lru::<i32, i32>::new(0).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Internal);
        assert!(e.cause().unwrap().message.starts_with("Invariant failed"));
    }

    #[test]
    fn handles_many_entries() {
        let mut lru = Lru::new(1000).unwrap();
        for i in 0..100_000 {
            lru.set(i, i);
        }
        assert_eq!(lru.len(), 1000);
        assert!(!lru.has(&98_999));
        assert!(lru.has(&99_000));
    }
}
