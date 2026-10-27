//! Specification pattern for search filters (port of `search/spec.ts`): small composable
//! predicates over entries. The combinators are the functions of [`search_spec`]
//! (TS `searchSpec`).

use std::fmt;
use std::sync::Arc;

/// A predicate that can be combined with `and`, `or` and `not` (TS `Spec<T>`, exported as
/// `SearchSpec`).
pub trait SearchSpec<T: ?Sized>: Send + Sync {
    /// Whether `candidate` satisfies the specification.
    fn is_satisfied_by(&self, candidate: &T) -> bool;
}

/// A shared, type-erased specification (what the combinators take and return).
pub type DynSpec<T> = Arc<dyn SearchSpec<T>>;

struct FnSpec<F>(F);

impl<T: ?Sized, F: Fn(&T) -> bool + Send + Sync> SearchSpec<T> for FnSpec<F> {
    fn is_satisfied_by(&self, candidate: &T) -> bool {
        (self.0)(candidate)
    }
}

impl<F> fmt::Debug for FnSpec<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FnSpec")
    }
}

/// The combinators of search specifications (TS `searchSpec`, `export * as searchSpec from
/// './spec.js'`).
pub mod search_spec {
    use std::collections::HashSet;
    use std::sync::Arc;

    use gitaverse_domain::RepoId;

    use super::{DynSpec, FnSpec};
    use crate::types::{SearchEntry, SearchKind};

    /// Builds a specification from a function.
    pub fn spec<T, F>(f: F) -> DynSpec<T>
    where
        T: ?Sized + 'static,
        F: Fn(&T) -> bool + Send + Sync + 'static,
    {
        Arc::new(FnSpec(f))
    }

    /// Satisfied when every specification is (vacuously true for none).
    pub fn and<T: ?Sized + 'static>(specs: impl IntoIterator<Item = DynSpec<T>>) -> DynSpec<T> {
        let specs: Vec<DynSpec<T>> = specs.into_iter().collect();
        spec(move |c: &T| specs.iter().all(|s| s.is_satisfied_by(c)))
    }

    /// Satisfied when some specification is (false for none).
    pub fn or<T: ?Sized + 'static>(specs: impl IntoIterator<Item = DynSpec<T>>) -> DynSpec<T> {
        let specs: Vec<DynSpec<T>> = specs.into_iter().collect();
        spec(move |c: &T| specs.iter().any(|s| s.is_satisfied_by(c)))
    }

    /// Satisfied when `s` is not.
    pub fn not<T: ?Sized + 'static>(s: DynSpec<T>) -> DynSpec<T> {
        spec(move |c: &T| !s.is_satisfied_by(c))
    }

    /// Entries of one of `kinds`.
    pub fn kind_is(kinds: impl IntoIterator<Item = SearchKind>) -> DynSpec<SearchEntry> {
        let set: HashSet<SearchKind> = kinds.into_iter().collect();
        spec(move |e: &SearchEntry| set.contains(&e.kind))
    }

    /// Entries of repository `id`, or not tied to a repository.
    pub fn in_repo_or_global(id: RepoId) -> DynSpec<SearchEntry> {
        spec(move |e: &SearchEntry| e.repo.as_ref().is_none_or(|r| *r == id))
    }

    /// Entries whose id starts with `prefix` (for example files under a directory).
    pub fn id_starts_with(prefix: impl Into<String>) -> DynSpec<SearchEntry> {
        let prefix = prefix.into();
        spec(move |e: &SearchEntry| e.id.starts_with(&prefix))
    }
}

#[cfg(test)]
mod tests {
    //! Port of `search/spec.test.ts`.

    use std::sync::atomic::{AtomicUsize, Ordering};

    use gitaverse_domain::RepoId;

    use super::search_spec::{and, id_starts_with, in_repo_or_global, kind_is, not, or, spec};
    use super::*;
    use crate::types::{SearchEntry, SearchKind};

    fn file(id: &str, repo: Option<&str>) -> SearchEntry {
        let mut e = SearchEntry::new(SearchKind::File, id, id);
        e.repo = repo.map(|r| RepoId::parse(r).expect("repo id"));
        e
    }

    fn tag() -> SearchEntry {
        SearchEntry::new(SearchKind::Tag, "v1", "v1")
    }

    #[test]
    fn wraps_a_function() {
        assert!(spec(|n: &i32| *n > 1).is_satisfied_by(&2));
        assert!(!spec(|n: &i32| *n > 1).is_satisfied_by(&1));
    }

    #[test]
    fn combines_with_and_or_and_not_including_the_empty_cases() {
        let yes = || spec(|_: &i32| true);
        let no = || spec(|_: &i32| false);
        assert!(and::<i32>([]).is_satisfied_by(&1));
        assert!(!or::<i32>([]).is_satisfied_by(&1));
        assert!(and([yes(), yes()]).is_satisfied_by(&1));
        assert!(!and([yes(), no()]).is_satisfied_by(&1));
        assert!(or([no(), yes()]).is_satisfied_by(&1));
        assert!(!or([no(), no()]).is_satisfied_by(&1));
        assert!(not(no()).is_satisfied_by(&1));
        assert!(not(not(yes())).is_satisfied_by(&1));
    }

    #[test]
    fn short_circuits() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let counting = spec(move |_: &i32| {
            counted.fetch_add(1, Ordering::SeqCst);
            true
        });
        or([Arc::clone(&counting), counting]).is_satisfied_by(&1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn kind_is_selects_kinds() {
        assert!(kind_is([SearchKind::File, SearchKind::Tag]).is_satisfied_by(&tag()));
        assert!(!kind_is([SearchKind::File]).is_satisfied_by(&tag()));
        assert!(!kind_is([]).is_satisfied_by(&tag()));
    }

    #[test]
    fn in_repo_or_global_keeps_one_repository_and_untied_entries() {
        let s = in_repo_or_global(RepoId::parse("r1").expect("repo id"));
        assert!(s.is_satisfied_by(&file("a", Some("r1"))));
        assert!(!s.is_satisfied_by(&file("a", Some("r2"))));
        assert!(s.is_satisfied_by(&tag()));
    }

    #[test]
    fn id_starts_with_matches_id_prefixes() {
        assert!(id_starts_with("src/").is_satisfied_by(&file("src/a.ts", None)));
        assert!(!id_starts_with("src/").is_satisfied_by(&file("lib/a.ts", None)));
        assert!(
            and([kind_is([SearchKind::File]), id_starts_with("src/")])
                .is_satisfied_by(&file("src/x", None))
        );
    }
}
