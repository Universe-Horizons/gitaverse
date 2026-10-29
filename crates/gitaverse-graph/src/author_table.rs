//! Interned author identities. Port of `graph/author-table.ts`.

use std::collections::HashMap;

use gitaverse_domain::Identity;
use gitaverse_kernel::{AppError, Result};

/// Interned author identities (Flyweight): each distinct `(name, email)` pair is stored once and
/// referred to by a dense integer id, so the graph store keeps one small number per commit.
///
/// Ids are assigned in first-seen order starting at 0 and never change. Names and e-mails are
/// compared exactly (git's `%aN`/`%aE` already applied `.mailmap`).
#[derive(Debug, Clone, Default)]
pub struct AuthorTable {
    /// name -> email -> id; nested so lookups borrow the inputs and allocate nothing.
    ids: HashMap<Box<str>, HashMap<Box<str>, u32>>,
    identities: Vec<Identity>,
}

impl AuthorTable {
    /// An empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of distinct identities.
    pub fn len(&self) -> usize {
        self.identities.len()
    }

    /// Whether the table holds no identity.
    pub fn is_empty(&self) -> bool {
        self.identities.is_empty()
    }

    /// The id of `(name, email)`, adding it on first sight.
    ///
    /// # Errors
    ///
    /// `Internal` once `u32::MAX` identities are interned (more than any repository has).
    pub fn intern(&mut self, name: &str, email: &str) -> Result<u32> {
        // Keyed by the pair itself, so no (name, email) split of the same characters collides.
        if let Some(&id) = self.ids.get(name).and_then(|m| m.get(email)) {
            return Ok(id);
        }
        let id = u32::try_from(self.identities.len())
            .ok()
            .filter(|&id| id < u32::MAX)
            .ok_or_else(|| AppError::internal("AuthorTable: too many authors"))?;
        self.identities.push(Identity::new(name, email));
        self.ids
            .entry(name.into())
            .or_default()
            .insert(email.into(), id);
        Ok(id)
    }

    /// The identity with id `id`.
    ///
    /// # Errors
    ///
    /// `Internal` for an id this table did not hand out (a defect).
    pub fn get(&self, id: u32) -> Result<&Identity> {
        usize::try_from(id)
            .ok()
            .and_then(|i| self.identities.get(i))
            .ok_or_else(|| AppError::internal(format!("AuthorTable: unknown author id {id}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interns_each_name_email_pair_once_and_returns_the_same_identity_object() {
        let mut t = AuthorTable::new();
        assert!(t.is_empty());
        let a = t.intern("Ada", "ada@x").unwrap();
        assert_eq!(t.intern("Ada", "ada@x").unwrap(), a);
        let b = t.intern("Ada", "ada@y").unwrap();
        let c = t.intern("", "").unwrap();
        assert_eq!([a, b, c], [0, 1, 2]);
        assert_eq!(t.len(), 3);
        assert!(!t.is_empty());
        assert_eq!(t.get(b).unwrap(), &Identity::new("Ada", "ada@y"));
        assert!(std::ptr::eq(t.get(a).unwrap(), t.get(a).unwrap()));
        // A name containing what looks like a separator does not collide.
        assert_ne!(
            t.intern("x\0y", "z").unwrap(),
            t.intern("x", "y\0z").unwrap()
        );
    }

    #[test]
    fn treats_an_unknown_id_as_a_defect() {
        let e = AuthorTable::new().get(0).unwrap_err();
        assert_eq!(e.code(), gitaverse_kernel::ErrorCode::Internal);
        assert!(e.cause().unwrap().message.contains("unknown author"));
    }
}
