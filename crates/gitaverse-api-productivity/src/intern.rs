//! Translation keys and parameter names chosen by clients (`notifications.notify`), as the
//! `&'static str` the kernel `Message` holds.
//!
//! The kernel `Message` keeps its key and parameter names as `&'static str` (they are
//! normally literals). A notification raised through the API carries the client's key and
//! names, so they are interned here: each distinct string is leaked once and reused. The
//! table is bounded ([`MAX_INTERNED`] strings of at most [`MAX_INTERNED_LEN`] bytes, about
//! 1 MiB): beyond it a new key becomes [`OVERFLOW_KEY`] and a new parameter name is dropped,
//! so a misbehaving client cannot grow the process without bound. The fallback text, which is
//! what a user sees without a translation, is always kept.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock, PoisonError};

/// Most distinct strings interned in the process.
pub(crate) const MAX_INTERNED: usize = 4096;
/// Longest string interned, in bytes.
pub(crate) const MAX_INTERNED_LEN: usize = 256;
/// The key of a client message once the table is full.
pub(crate) const OVERFLOW_KEY: &str = "notification.message";

fn table() -> &'static Mutex<HashSet<&'static str>> {
    static TABLE: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashSet::new()))
}

/// `s` as a `&'static str`, or `None` when it is too long or the table is full.
pub(crate) fn intern(s: &str) -> Option<&'static str> {
    if s.len() > MAX_INTERNED_LEN {
        return None;
    }
    let mut table = table().lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = table.get(s) {
        return Some(known);
    }
    if table.len() >= MAX_INTERNED {
        return None;
    }
    let leaked: &'static str = Box::leak(s.to_owned().into_boxed_str());
    table.insert(leaked);
    Some(leaked)
}

/// A message key: interned, or [`OVERFLOW_KEY`].
pub(crate) fn key(s: &str) -> &'static str {
    intern(s).unwrap_or(OVERFLOW_KEY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interns_once_and_refuses_long_strings() {
        let a = intern("demo.hello").unwrap();
        let b = intern("demo.hello").unwrap();
        assert!(std::ptr::eq(a, b));
        assert_eq!(intern(&"x".repeat(MAX_INTERNED_LEN + 1)), None);
        assert_eq!(key(&"y".repeat(MAX_INTERNED_LEN + 1)), OVERFLOW_KEY);
    }
}
