//! An insertion-ordered hash map with O(1) move-to-back and pop-front: the storage of the LRU
//! caches (the role JavaScript's insertion-ordered `Map` plays in TypeScript).

use std::collections::HashMap;
use std::hash::Hash;

struct Node<K, V> {
    key: K,
    value: V,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Entries ordered from front (oldest) to back (newest).
pub(crate) struct LinkedMap<K, V> {
    index: HashMap<K, usize>,
    nodes: Vec<Option<Node<K, V>>>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl<K, V> LinkedMap<K, V> {
    pub(crate) fn len(&self) -> usize {
        self.index.len()
    }

    pub(crate) fn clear(&mut self) {
        self.index.clear();
        self.nodes.clear();
        self.free.clear();
        self.head = None;
        self.tail = None;
    }
}

impl<K: Hash + Eq + Clone, V> LinkedMap<K, V> {
    pub(crate) fn new() -> Self {
        Self {
            index: HashMap::new(),
            nodes: Vec::new(),
            free: Vec::new(),
            head: None,
            tail: None,
        }
    }

    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.index.contains_key(key)
    }

    fn node(&self, i: usize) -> Option<&Node<K, V>> {
        self.nodes.get(i).and_then(Option::as_ref)
    }

    fn node_mut(&mut self, i: usize) -> Option<&mut Node<K, V>> {
        self.nodes.get_mut(i).and_then(Option::as_mut)
    }

    /// The value without changing the order.
    pub(crate) fn peek(&self, key: &K) -> Option<&V> {
        let i = *self.index.get(key)?;
        self.node(i).map(|n| &n.value)
    }

    /// The value, moving the entry to the back.
    pub(crate) fn get_refresh(&mut self, key: &K) -> Option<&V> {
        let i = *self.index.get(key)?;
        self.unlink(i);
        self.link_back(i);
        self.node(i).map(|n| &n.value)
    }

    /// Inserts at the back, replacing (and returning) a previous value for `key`.
    pub(crate) fn insert_back(&mut self, key: K, value: V) -> Option<V> {
        let old = self.remove(&key);
        let node = Node {
            key: key.clone(),
            value,
            prev: None,
            next: None,
        };
        let i = if let Some(i) = self.free.pop() {
            if let Some(slot) = self.nodes.get_mut(i) {
                *slot = Some(node);
            }
            i
        } else {
            self.nodes.push(Some(node));
            self.nodes.len() - 1
        };
        self.index.insert(key, i);
        self.link_back(i);
        old
    }

    pub(crate) fn remove(&mut self, key: &K) -> Option<V> {
        let i = self.index.remove(key)?;
        self.unlink(i);
        let node = self.nodes.get_mut(i).and_then(Option::take)?;
        self.free.push(i);
        Some(node.value)
    }

    pub(crate) fn pop_front(&mut self) -> Option<(K, V)> {
        let i = self.head?;
        self.unlink(i);
        let node = self.nodes.get_mut(i).and_then(Option::take)?;
        self.index.remove(&node.key);
        self.free.push(i);
        Some((node.key, node.value))
    }

    /// Keys from front (oldest) to back (newest).
    pub(crate) fn keys(&self) -> impl Iterator<Item = &K> {
        std::iter::successors(self.head.and_then(|i| self.node(i)), |n| {
            n.next.and_then(|i| self.node(i))
        })
        .map(|n| &n.key)
    }

    fn unlink(&mut self, i: usize) {
        let Some((prev, next)) = self.node(i).map(|n| (n.prev, n.next)) else {
            return;
        };
        match prev {
            Some(p) => {
                if let Some(n) = self.node_mut(p) {
                    n.next = next;
                }
            }
            None => self.head = next,
        }
        match next {
            Some(nx) => {
                if let Some(n) = self.node_mut(nx) {
                    n.prev = prev;
                }
            }
            None => self.tail = prev,
        }
        if let Some(n) = self.node_mut(i) {
            n.prev = None;
            n.next = None;
        }
    }

    fn link_back(&mut self, i: usize) {
        let tail = self.tail;
        if let Some(n) = self.node_mut(i) {
            n.prev = tail;
            n.next = None;
        }
        match tail {
            Some(t) => {
                if let Some(n) = self.node_mut(t) {
                    n.next = Some(i);
                }
            }
            None => self.head = Some(i),
        }
        self.tail = Some(i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_insertion_order_with_refresh_and_removal() {
        let mut m = LinkedMap::new();
        m.insert_back("a", 1);
        m.insert_back("b", 2);
        m.insert_back("c", 3);
        assert_eq!(m.get_refresh(&"a"), Some(&1));
        assert_eq!(m.keys().copied().collect::<Vec<_>>(), ["b", "c", "a"]);
        assert_eq!(m.remove(&"c"), Some(3));
        assert_eq!(m.insert_back("b", 20), Some(2));
        assert_eq!(m.keys().copied().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(m.pop_front(), Some(("a", 1)));
        m.insert_back("d", 4);
        assert_eq!(m.keys().copied().collect::<Vec<_>>(), ["b", "d"]);
        assert_eq!(m.len(), 2);
        assert_eq!(m.peek(&"d"), Some(&4));
        m.clear();
        assert_eq!(m.pop_front(), None);
        assert!(!m.contains_key(&"b"));
    }
}
