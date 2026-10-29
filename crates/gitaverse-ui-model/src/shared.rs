//! [`Shared`] and [`Extras`]: a copy-on-write list and map for the large parts of [`AppState`](crate::AppState).
//!
//! The store publishes every change as a new `Arc<AppState>` and edits a copy of the current
//! one (`AppStore::update`, TS `set` with a spread). With the commits and lanes as plain
//! vectors, that copy cloned a 100,000-commit history on every hover and keystroke (about
//! 34 ms, the wave 6 audit). A `Shared` list is one `Arc`: copying the state copies a pointer,
//! and the list itself is copied only when an edit changes it while another state still
//! shares it (`Arc::make_mut`). Views compare lists by pointer first ([`Shared::ptr_eq`]), so
//! an unchanged history costs nothing to recognise.
//!
//! It reads like the `Vec` it wraps (`Deref`), and edits go through `DerefMut`
//! (`s.commits.push(..)`, `s.lanes[i].kind = ..`, `for c in &mut s.commits`); a new list is
//! assigned with `.into()` or collected (`FromIterator`).
//!
//! [`Extras`] is the same idea for a map: what is loaded for a commit after its history,
//! kept beside the list so that loading it does not copy the list.

use std::collections::HashMap;
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use crate::types::CommitExtra;

/// A copy-on-write `Vec<T>` behind an `Arc` (see the module docs).
pub struct Shared<T>(Arc<Vec<T>>);

impl<T> Shared<T> {
    /// An empty list.
    pub fn new() -> Self {
        Self(Arc::new(Vec::new()))
    }

    /// Whether `a` and `b` are the same list (one is a copy of the other's pointer): equal
    /// without looking at the items.
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }
}

impl<T: Clone> Shared<T> {
    /// The items as a `Vec`, without copying when this was the only reference.
    pub fn into_vec(self) -> Vec<T> {
        Arc::try_unwrap(self.0).unwrap_or_else(|shared| (*shared).clone())
    }
}

impl<T> Default for Shared<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Clone for Shared<T> {
    /// Copies the pointer, not the items.
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Deref for Shared<T> {
    type Target = Vec<T>;

    fn deref(&self) -> &Vec<T> {
        &self.0
    }
}

impl<T: Clone> DerefMut for Shared<T> {
    /// The items to edit, copied first when another state shares them.
    fn deref_mut(&mut self) -> &mut Vec<T> {
        Arc::make_mut(&mut self.0)
    }
}

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        Self::ptr_eq(self, other) || *self.0 == *other.0
    }
}

impl<T: Eq> Eq for Shared<T> {}

impl<T: fmt::Debug> fmt::Debug for Shared<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl<T> From<Vec<T>> for Shared<T> {
    fn from(items: Vec<T>) -> Self {
        Self(Arc::new(items))
    }
}

impl<T> FromIterator<T> for Shared<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self(Arc::new(iter.into_iter().collect()))
    }
}

impl<'a, T> IntoIterator for &'a Shared<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a, T: Clone> IntoIterator for &'a mut Shared<T> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        Arc::make_mut(&mut self.0).iter_mut()
    }
}

impl<T: PartialEq> PartialEq<Vec<T>> for Shared<T> {
    fn eq(&self, other: &Vec<T>) -> bool {
        *self.0 == *other
    }
}

impl<T: PartialEq> PartialEq<[T]> for Shared<T> {
    fn eq(&self, other: &[T]) -> bool {
        self.0.as_slice() == other
    }
}

impl<T: PartialEq, const N: usize> PartialEq<[T; N]> for Shared<T> {
    fn eq(&self, other: &[T; N]) -> bool {
        self.0.as_slice() == other.as_slice()
    }
}

/// What was loaded for commits after their history, by commit id ([`CommitExtra`]), as a
/// copy-on-write map: copying the state copies a pointer, and an edit copies the map (ids and
/// pointers, a few hundred entries at most) and only the entries it changes. Kept beside the
/// commit list, it lets a selection or a background size load leave that list, and the graph
/// index built from it, untouched.
#[derive(Clone, Default)]
pub struct Extras(Arc<HashMap<String, Arc<CommitExtra>>>);

impl Extras {
    /// What was loaded for commit `id`.
    pub fn get(&self, id: &str) -> Option<&CommitExtra> {
        self.0.get(id).map(AsRef::as_ref)
    }

    /// Edits what was loaded for commit `id`, starting from nothing.
    pub fn edit(&mut self, id: &str, f: impl FnOnce(&mut CommitExtra)) {
        let map = Arc::make_mut(&mut self.0);
        if let Some(entry) = map.get_mut(id) {
            f(Arc::make_mut(entry));
        } else {
            let mut extra = CommitExtra::default();
            f(&mut extra);
            map.insert(id.to_owned(), Arc::new(extra));
        }
    }

    /// Keeps the commits for which `keep` is true; does not copy the map when all are kept.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        if self.0.keys().all(|id| keep(id)) {
            return;
        }
        Arc::make_mut(&mut self.0).retain(|id, _| keep(id));
    }

    /// The commits with something loaded.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// True when nothing was loaded.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The loaded entries, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &CommitExtra)> {
        self.0.iter().map(|(id, e)| (id.as_str(), e.as_ref()))
    }

    /// Whether `a` and `b` are the same map (one is a copy of the other's pointer).
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }
}

impl PartialEq for Extras {
    fn eq(&self, other: &Self) -> bool {
        Self::ptr_eq(self, other) || *self.0 == *other.0
    }
}

impl Eq for Extras {}

impl fmt::Debug for Extras {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_share_the_items_until_one_is_edited() {
        let a: Shared<u32> = vec![1, 2, 3].into();
        let mut b = a.clone();
        assert!(Shared::ptr_eq(&a, &b));
        assert_eq!(a, b);
        b.push(4);
        assert!(!Shared::ptr_eq(&a, &b));
        assert_eq!(*a, vec![1, 2, 3]);
        assert_eq!(*b, vec![1, 2, 3, 4]);
        // An edit of a list nobody shares does not copy it.
        let before = b.as_ptr();
        b[0] = 9;
        assert_eq!(b.as_ptr(), before);
    }

    #[test]
    fn reads_and_edits_like_a_vec() {
        let mut list: Shared<String> = ["a", "b"].iter().map(|s| (*s).to_owned()).collect();
        for item in &mut list {
            item.push('!');
        }
        let read: Vec<&str> = (&list).into_iter().map(String::as_str).collect();
        assert_eq!(read, ["a!", "b!"]);
        list.retain(|s| s != "a!");
        assert_eq!(list, vec!["b!".to_owned()]);
        assert_eq!(list, ["b!".to_owned()]);
        assert_eq!(list.clone().into_vec(), vec!["b!".to_owned()]);
        assert_eq!(format!("{list:?}"), "[\"b!\"]");
        assert!(Shared::<u8>::default().is_empty());
    }

    #[test]
    fn extras_copy_only_what_an_edit_changes() {
        let mut a = Extras::default();
        assert!(a.is_empty());
        a.edit("c1", |e| e.body = "one".to_owned());
        a.edit("c2", |e| e.signed = Some(true));
        let mut b = a.clone();
        assert!(Extras::ptr_eq(&a, &b));
        b.edit("c1", |e| e.co.push("ann".to_owned()));
        assert!(!Extras::ptr_eq(&a, &b));
        assert_eq!(a.get("c1").map(|e| e.co.len()), Some(0));
        assert_eq!(b.get("c1").map(|e| e.body.as_str()), Some("one"));
        assert_eq!(b.get("c1").map(|e| e.co.len()), Some(1));
        // The entry nobody edited is still the same allocation in both maps.
        assert!(std::ptr::eq(a.get("c2").unwrap(), b.get("c2").unwrap()));
        assert_ne!(a, b);
        // Keeping everything does not copy; dropping an id does.
        let c = b.clone();
        b.retain(|_| true);
        assert!(Extras::ptr_eq(&b, &c));
        b.retain(|id| id == "c2");
        assert_eq!(b.len(), 1);
        assert_eq!(c.len(), 2);
        assert_eq!(b.iter().map(|(id, _)| id).collect::<Vec<_>>(), ["c2"]);
        assert!(format!("{b:?}").contains("c2"));
    }
}
